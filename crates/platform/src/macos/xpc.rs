//! The little that is needed of XPC, the only connection of macOS where the system itself
//! checks which program sent a message.

use block2::{Block, RcBlock};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};

type Raw = *mut c_void;
type Handler = Block<dyn Fn(Raw)>;

#[repr(C)]
struct Type {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    static _xpc_type_dictionary: Type;
    static _xpc_type_connection: Type;
    fn xpc_get_type(object: Raw) -> *const Type;
    fn xpc_retain(object: Raw) -> Raw;
    fn xpc_release(object: Raw);
    fn xpc_connection_create_mach_service(name: *const c_char, queue: Raw, flags: u64) -> Raw;
    fn xpc_connection_set_event_handler(connection: Raw, handler: &Handler);
    fn xpc_connection_set_peer_code_signing_requirement(connection: Raw, requirement: *const c_char) -> c_int;
    fn xpc_connection_resume(connection: Raw);
    fn xpc_connection_cancel(connection: Raw);
    fn xpc_connection_get_euid(connection: Raw) -> u32;
    fn xpc_connection_send_message_with_reply(connection: Raw, message: Raw, queue: Raw, handler: &Handler);
    fn xpc_dictionary_create(keys: *const c_void, values: *const c_void, count: usize) -> Raw;
    fn xpc_dictionary_set_string(message: Raw, key: *const c_char, value: *const c_char);
    fn xpc_dictionary_get_string(message: Raw, key: *const c_char) -> *const c_char;
    fn xpc_dictionary_set_data(message: Raw, key: *const c_char, value: *const c_void, length: usize);
    fn xpc_dictionary_get_data(message: Raw, key: *const c_char, length: *mut usize) -> *const c_void;
    fn xpc_dictionary_get_bool(message: Raw, key: *const c_char) -> bool;
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> Raw;
}

const LISTENER: u64 = 1;

/// Any object of XPC. They count their owners.
struct Object(Raw);

// SAFETY: XPC objects can be used from every thread.
unsafe impl Send for Object {}
unsafe impl Sync for Object {}

impl Clone for Object {
    fn clone(&self) -> Self {
        // SAFETY: the object is alive as long as `self`.
        Self(unsafe { xpc_retain(self.0) })
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: this owner is counted.
        unsafe { xpc_release(self.0) }
    }
}

impl Object {
    /// Of an object that belongs to XPC, such as the argument of a handler.
    fn keep(raw: Raw) -> Self {
        // SAFETY: XPC passes only live objects.
        Self(unsafe { xpc_retain(raw) })
    }

    fn is(&self, kind: *const Type) -> bool {
        // SAFETY: the object is alive.
        std::ptr::eq(unsafe { xpc_get_type(self.0) }, kind)
    }
}

pub struct Message(Object);

impl Message {
    pub fn new() -> Self {
        // SAFETY: an empty dictionary has no keys and values.
        Self(Object(unsafe { xpc_dictionary_create(null(), null(), 0) }))
    }

    /// Nothing if it is an error, for example because the other end is gone.
    fn received(raw: Raw) -> Option<Self> {
        let object = Object::keep(raw);
        object.is(&raw const _xpc_type_dictionary).then_some(Self(object))
    }

    pub fn text(self, key: &CStr, value: &str) -> Self {
        let value = CString::new(value.replace('\0', "")).unwrap_or_default();
        // SAFETY: both strings end with a zero and are copied.
        unsafe { xpc_dictionary_set_string(self.0.0, key.as_ptr(), value.as_ptr()) };
        self
    }

    pub fn data(self, key: &CStr, value: &[u8]) -> Self {
        // SAFETY: the bytes are copied.
        unsafe { xpc_dictionary_set_data(self.0.0, key.as_ptr(), value.as_ptr().cast(), value.len()) };
        self
    }

    pub fn get_text(&self, key: &CStr) -> Option<String> {
        // SAFETY: the message owns the string, which is copied here.
        unsafe {
            let text = xpc_dictionary_get_string(self.0.0, key.as_ptr());
            (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned())
        }
    }

    pub fn get_data(&self, key: &CStr) -> Option<Vec<u8>> {
        let mut length = 0;
        // SAFETY: the message owns the bytes, which are copied here.
        unsafe {
            let data = xpc_dictionary_get_data(self.0.0, key.as_ptr(), &mut length);
            (!data.is_null()).then(|| std::slice::from_raw_parts(data.cast::<u8>(), length).to_vec())
        }
    }

    pub fn is_set(&self, key: &CStr) -> bool {
        // SAFETY: a missing value is false.
        unsafe { xpc_dictionary_get_bool(self.0.0, key.as_ptr()) }
    }
}

#[derive(Clone)]
pub struct Connection(Object);

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        self.0.0 == other.0.0
    }
}

impl Connection {
    /// Accepts connections to a name that launchd gave to this program.
    pub fn listener(name: &str) -> Self {
        let name = CString::new(name).expect("a name without zeros");
        // SAFETY: the name is copied. No queue means the default one.
        Self(Object(unsafe { xpc_connection_create_mach_service(name.as_ptr(), null_mut(), LISTENER) }))
    }

    /// Which user the other end runs as, according to the kernel.
    pub fn user(&self) -> u32 {
        // SAFETY: the connection is alive.
        unsafe { xpc_connection_get_euid(self.0.0) }
    }

    /// Calls `handler` with every new connection.
    pub fn accept(&self, handler: impl Fn(Connection) + 'static) {
        self.handle(move |raw| {
            let object = Object::keep(raw);
            if object.is(&raw const _xpc_type_connection) {
                handler(Connection(object));
            }
        });
    }

    /// Calls `handler` with every message, and with nothing once the connection is over.
    /// macOS drops messages of programs that do not meet the requirement.
    pub fn receive(&self, requirement: &str, handler: impl Fn(Option<Message>) + 'static) -> Result<(), String> {
        let text = CString::new(requirement).map_err(|e| e.to_string())?;
        // SAFETY: the text is copied.
        if unsafe { xpc_connection_set_peer_code_signing_requirement(self.0.0, text.as_ptr()) } != 0 {
            // It has to be resumed before it can be released.
            self.handle(|_| {});
            // SAFETY: the connection is alive.
            unsafe { xpc_connection_cancel(self.0.0) };
            return Err(format!("not a code signing requirement: {requirement}"));
        }
        self.handle(move |raw| handler(Message::received(raw)));
        Ok(())
    }

    fn handle(&self, handler: impl Fn(Raw) + 'static) {
        let block = RcBlock::new(handler);
        // SAFETY: XPC copies the block.
        unsafe {
            xpc_connection_set_event_handler(self.0.0, &block);
            xpc_connection_resume(self.0.0);
        }
    }

    /// Waits for the answer, however long it takes. Nothing if the other end is gone.
    pub fn ask(&self, message: Message) -> Option<Message> {
        let (tx, rx) = std::sync::mpsc::channel();
        let block = RcBlock::new(move |raw| {
            let _ = tx.send(Message::received(raw));
        });
        // SAFETY: XPC copies the block and calls it once, also when the connection ends.
        unsafe {
            let queue = dispatch_get_global_queue(0, 0);
            xpc_connection_send_message_with_reply(self.0.0, message.0.0, queue, &block);
        }
        drop(block);
        rx.recv().ok().flatten()
    }
}

/// Both ends in one program.
#[cfg(test)]
pub mod test {
    use super::*;

    unsafe extern "C" {
        fn xpc_connection_create(name: *const c_char, queue: Raw) -> Raw;
        fn xpc_endpoint_create(connection: Raw) -> Raw;
        fn xpc_connection_create_from_endpoint(endpoint: Raw) -> Raw;
        fn xpc_connection_send_message(connection: Raw, message: Raw);
        fn xpc_dictionary_create_reply(message: Raw) -> Raw;
        fn xpc_dictionary_set_bool(message: Raw, key: *const c_char, value: bool);
    }

    pub fn anonymous() -> Connection {
        // SAFETY: neither a name nor a queue is needed.
        Connection(Object(unsafe { xpc_connection_create(null(), null_mut()) }))
    }

    impl Message {
        pub fn flag(self, key: &CStr) -> Self {
            // SAFETY: the message is alive.
            unsafe { xpc_dictionary_set_bool(self.0.0, key.as_ptr(), true) };
            self
        }
    }

    /// Connects and answers each message with what `answer` adds to the reply.
    pub fn client(listener: &Connection, answer: impl Fn(&Message, Message) -> Message + 'static) -> Connection {
        // SAFETY: the listener is alive; the endpoint is released at the end.
        let me = unsafe {
            let endpoint = Object(xpc_endpoint_create(listener.0.0));
            Connection(Object(xpc_connection_create_from_endpoint(endpoint.0)))
        };
        let raw = me.0.0 as usize;
        me.handle(move |message| {
            let Some(message) = Message::received(message) else { return };
            // SAFETY: a message from the other end can be answered once.
            unsafe {
                let reply = answer(&message, Message(Object(xpc_dictionary_create_reply(message.0.0))));
                xpc_connection_send_message(raw as Raw, reply.0.0);
            }
        });
        // SAFETY: both are alive.
        unsafe { xpc_connection_send_message(me.0.0, Message::new().0.0) };
        me
    }

    pub fn close(connection: &Connection) {
        // SAFETY: the connection is alive.
        unsafe { xpc_connection_cancel(connection.0.0) };
    }
}
