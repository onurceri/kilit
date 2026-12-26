// Asks the human with Touch ID, for the service, which has no screen. launchd starts it for
// everyone who logs in, and its signature forbids anyone else to: the starter could otherwise
// stand between this program and the system. For the same reason it takes nothing from its
// arguments, its environment or files.
//
// A program that fakes a "yes" gains nothing. The service only believes a number that this
// Mac's Secure Enclave computes after the human agreed.
import CryptoKit
import Foundation
import LocalAuthentication
import XPC

#if TESTING
let service = "@ID@.approval.test", flags: UInt64 = 0
#else
// Privileged: only root can offer this name, not another program of the human.
let service = "@ID@.approval", flags = UInt64(XPC_CONNECTION_MACH_SERVICE_PRIVILEGED)
#endif

typealias Key = SecureEnclave.P256.KeyAgreement.PrivateKey

/// Usable on this Mac only, each time with Touch ID, Apple Watch or the login password.
let access = SecAccessControlCreateWithFlags(
    nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .userPresence], nil)!

func data(_ message: xpc_object_t, _ name: String) -> Data? {
    var length = 0
    guard let bytes = xpc_dictionary_get_data(message, name, &length) else { return nil }
    return Data(bytes: bytes, count: length)
}

func set(_ reply: xpc_object_t, _ name: String, _ value: Data) {
    value.withUnsafeBytes { xpc_dictionary_set_data(reply, name, $0.baseAddress!, $0.count) }
}

func newKey(_ reply: xpc_object_t) {
    guard SecureEnclave.isAvailable else { return xpc_dictionary_set_bool(reply, "no_chip", true) }
    do {
        let key = try Key(accessControl: access)
        set(reply, "key", key.dataRepresentation)
        set(reply, "public", key.publicKey.x963Representation)
    } catch {
        xpc_dictionary_set_string(reply, "error", "the Secure Enclave made no key: \(error.localizedDescription)")
    }
}

func context() -> LAContext {
    let context = LAContext()
    #if TESTING
    context.interactionNotAllowed = true
    #endif
    return context
}

func explain(_ error: Error?, _ reply: xpc_object_t) {
    switch (error as? LAError)?.code {
    case .userCancel, .userFallback, .systemCancel, .appCancel, .authenticationFailed:
        xpc_dictionary_set_bool(reply, "declined", true)
    default:
        xpc_dictionary_set_string(reply, "error", error?.localizedDescription ?? "macOS could not ask")
    }
}

func ask(_ reason: String, _ message: xpc_object_t, _ reply: xpc_object_t, _ done: @escaping () -> Void) {
    let context = context()
    guard let saved = data(message, "key"), let point = data(message, "point") else {
        // An old Mac without the chip.
        return context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { ok, error in
            if ok { xpc_dictionary_set_bool(reply, "agreed", true) } else { explain(error, reply) }
            done()
        }
    }
    guard let key = try? Key(dataRepresentation: saved, authenticationContext: context) else {
        xpc_dictionary_set_bool(reply, "unknown_key", true)
        return done()
    }
    context.evaluateAccessControl(access, operation: .useKeyKeyExchange, localizedReason: reason) { ok, error in
        defer { done() }
        guard ok else { return explain(error, reply) }
        do {
            let other = try P256.KeyAgreement.PublicKey(x963Representation: point)
            let secret = try key.sharedSecretFromKeyAgreement(with: other)
            set(reply, "secret", secret.withUnsafeBytes { Data($0) })
        } catch {
            explain(error, reply)
        }
    }
}

let connection = xpc_connection_create_mach_service(service, .main, flags)

/// The service learns of this program with its first message.
func hello() {
    xpc_connection_send_message(connection, xpc_dictionary_create(nil, nil, 0))
}

xpc_connection_set_event_handler(connection) { message in
    if xpc_get_type(message) == XPC_TYPE_DICTIONARY {
        guard let reply = xpc_dictionary_create_reply(message) else { return }
        let done = { xpc_connection_send_message(connection, reply) }
        if let reason = xpc_dictionary_get_string(message, "reason") {
            ask(String(cString: reason), message, reply, done)
        } else {
            newKey(reply)
            done()
        }
    } else if xpc_equal(message, XPC_ERROR_CONNECTION_INTERRUPTED) {
        // The service stopped, and starts again.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1, execute: hello)
    } else {
        // launchd starts this program again.
        exit(1)
    }
}
xpc_connection_resume(connection)
hello()
dispatchMain()
