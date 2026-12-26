//! Hides real values in what a host sends back, so that an echo does not show the
//! key: exact copies, in any case, and copies in the usual encodings, up to three of
//! them around each other. Not copies in parts, or changed in a way of the host's own.

use crate::BoxError;
use flate2::write::{MultiGzDecoder, ZlibDecoder};
use hyper::body::{Body, Bytes, Frame, SizeHint};
use hyper::header::{self, HeaderMap, HeaderValue};
use std::borrow::Cow;
use std::io::Write;
use std::ops::Range;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

/// Encodings around each other that are undone.
const LAYERS: usize = 3;
/// What an encoding can make of one byte, `\u0041`, in every layer.
const LONGEST: usize = 6usize.pow(LAYERS as u32);
/// Compressed data is undone in pieces of this size, each of which can grow a thousandfold.
const PIECE: usize = 1024;

pub(crate) struct Mask {
    /// In lower case. The longest first, in case one value starts with another.
    values: Vec<Zeroizing<Vec<u8>>>,
}

/// Decoded text, and where in the original each byte comes from.
struct View<'a> {
    text: Cow<'a, [u8]>,
    /// Empty if nothing was decoded, or nobody asked.
    from: Vec<(u32, u32)>,
    /// Whether somebody asks. Most data has no key in it, and knowing that is faster.
    exact: bool,
}

impl View<'_> {
    fn source(&self, r: Range<usize>) -> Range<usize> {
        if self.from.is_empty() { r } else { self.from[r.start].0 as usize..self.from[r.end - 1].1 as usize }
    }

    fn push(&self, to: &mut View<'static>, byte: u8, r: Range<usize>) {
        to.text.to_mut().push(byte);
        if self.exact {
            let r = self.source(r);
            to.from.push((r.start as u32, r.end as u32));
        }
    }

    fn empty(&self, size: usize) -> View<'static> {
        View { text: Cow::Owned(Vec::with_capacity(size)), from: Vec::new(), exact: self.exact }
    }

    /// `%41`, `\u0041`, `\x41`, `\/`, `&#65;`, `&#x41;` and `&amp;`. `None` if there are none.
    fn unescaped(&self) -> Option<View<'static>> {
        let t = &*self.text;
        memchr::memchr3(b'%', b'\\', b'&', t)?;
        let (mut out, mut at, mut changed) = (self.empty(t.len()), 0, false);
        while at < t.len() {
            let escape = if matches!(t[at], b'%' | b'\\' | b'&') { unescape(&t[at..]) } else { None };
            let (byte, len) = escape.unwrap_or((t[at], 1));
            changed |= len > 1;
            self.push(&mut out, byte, at..at + len);
            at += len;
        }
        changed.then_some(out)
    }

    /// Every way to read a run of characters as numbers of `bits` bits. A run can start
    /// before the encoded part does, so each possible start counts.
    fn decoded(&self, bits: u32, digits: &[u8; 256], shortest: usize) -> Vec<View<'static>> {
        let t = &*self.text;
        let starts = if bits == 4 { 2 } else { 4 };
        // Long base64 often has line breaks.
        let part = |b: u8| digits[b as usize] != NONE || bits == 6 && (b == b'\n' || b == b'\r');
        let (mut views, mut at) = (Vec::new(), 0);
        while at < t.len() {
            let start = at;
            while at < t.len() && part(t[at]) {
                at += 1;
            }
            let run = start..at;
            at += 1;
            if run.len() * (bits as usize) < shortest * 8 {
                continue;
            }
            for skip in 0..starts {
                let mut out = self.empty(run.len() * bits as usize / 8);
                let (mut buffer, mut filled, mut before) = (0u32, 0, 0);
                let used = run.clone().filter(|i| digits[t[*i] as usize] != NONE).skip(skip);
                for i in used {
                    buffer = buffer << bits | u32::from(digits[t[i] as usize]);
                    filled += bits;
                    if filled >= 8 {
                        filled -= 8;
                        // The bits of a byte are always in two characters.
                        self.push(&mut out, (buffer >> filled) as u8, before..i + 1);
                    }
                    before = i;
                }
                views.push(out);
            }
        }
        views
    }
}

/// Not a digit.
const NONE: u8 = 0xff;
const HEX: [u8; 256] = digits(b"0123456789abcdef", b"0123456789ABCDEF");
const BASE64: [u8; 256] = digits(
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_",
);

const fn digits<const N: usize>(usual: &[u8; N], other: &[u8; N]) -> [u8; 256] {
    let (mut table, mut i) = ([NONE; 256], 0);
    while i < N {
        table[usual[i] as usize] = i as u8;
        table[other[i] as usize] = i as u8;
        i += 1;
    }
    table
}

/// The character that an escape at the start of the text means, and its length.
fn unescape(t: &[u8]) -> Option<(u8, usize)> {
    let number = |digits: &[u8], base: u32| {
        let n = u32::from_str_radix(std::str::from_utf8(digits).ok()?, base).ok()?;
        u8::try_from(n).ok().filter(|_| digits[0] != b'+')
    };
    match (t[0], *t.get(1)?) {
        (b'%', _) => Some((number(t.get(1..3)?, 16)?, 3)),
        (b'\\', b'u') => Some((number(t.get(2..6)?, 16)?, 6)),
        (b'\\', b'x') => Some((number(t.get(2..4)?, 16)?, 4)),
        (b'\\', b'n') => Some((b'\n', 2)),
        (b'\\', b'r') => Some((b'\r', 2)),
        (b'\\', c) if c.is_ascii_punctuation() => Some((c, 2)),
        (b'&', _) => {
            let end = t.iter().take(12).position(|b| *b == b';')?;
            let byte = match &t[1..end] {
                [b'#', b'x' | b'X', digits @ ..] if !digits.is_empty() => number(digits, 16)?,
                [b'#', digits @ ..] if !digits.is_empty() => number(digits, 10)?,
                b"amp" => b'&',
                b"lt" => b'<',
                b"gt" => b'>',
                b"quot" => b'"',
                b"apos" => b'\'',
                _ => return None,
            };
            Some((byte, end + 1))
        }
        _ => None,
    }
}

impl Mask {
    pub fn new(values: Vec<Zeroizing<String>>) -> Self {
        let mut values: Vec<_> = values.iter().map(|v| Zeroizing::new(v.to_ascii_lowercase().into_bytes())).collect();
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        Self { values }
    }

    /// Overwrites every value. The length stays, and with it `Content-Length`.
    fn cover(&self, data: &mut [u8]) -> bool {
        for exact in [false, true] {
            let mut found = Vec::new();
            self.search(&View { text: Cow::Borrowed(data), from: Vec::new(), exact }, LAYERS, &mut found);
            if found.is_empty() {
                return false;
            }
            if exact {
                found.into_iter().for_each(|r| data[r].fill(b'*'));
            }
        }
        true
    }

    fn search(&self, view: &View, layers: usize, found: &mut Vec<Range<usize>>) {
        let shortest = self.values.last().map_or(usize::MAX, |v| v.len());
        if shortest > view.text.len() {
            return;
        }
        let lower = Zeroizing::new(view.text.to_ascii_lowercase());
        for value in &self.values {
            found.extend(memchr::memmem::find_iter(&lower, &**value).map(|at| view.source(at..at + value.len())));
        }
        if layers > 0 {
            let all = view.unescaped().into_iter();
            let all = all.chain(view.decoded(4, &HEX, shortest)).chain(view.decoded(6, &BASE64, shortest));
            all.for_each(|v| self.search(&v, layers - 1, found));
        }
    }

    pub fn headers(&self, headers: &mut HeaderMap) {
        let names: Vec<_> =
            headers.keys().filter(|n| self.cover(&mut n.as_str().to_owned().into_bytes())).cloned().collect();
        names.iter().for_each(|name| drop(headers.remove(name)));
        for header in headers.values_mut() {
            let mut data = header.as_bytes().to_vec();
            if self.cover(&mut data) {
                *header = HeaderValue::from_bytes(&data).unwrap_or(HeaderValue::from_static("*"));
            }
        }
    }

    /// How many bytes at the end could belong to a key that continues. Looks only at
    /// the kind of characters: waiting just for the start of a real value would tell
    /// a client that watches the time whether it guessed that start.
    fn unfinished(&self, data: &[u8]) -> usize {
        let usual = |b: &u8| b.is_ascii_alphanumeric() || b"-_.:+/=~%\\&#;".contains(b);
        let all_usual = self.values.iter().all(|v| v.iter().all(usual));
        let longest = self.values.first().map_or(0, |v| v.len() * LONGEST);
        let part = |b: &&u8| if all_usual { usual(b) } else { b.is_ascii_graphic() };
        let run = |data: &[u8]| data.iter().rev().take(longest).take_while(part).count();
        let mut held = run(data);
        // Long Base64 goes on after a line break, unlike anything else that is sent in pieces.
        loop {
            let before = &data[..data.len() - held];
            let line = before.strip_suffix(b"\n").map(|b| b.strip_suffix(b"\r").unwrap_or(b));
            match line.map(|line| (before.len() - line.len(), run(line))) {
                Some((end, length)) if length >= 60 && held < longest => held += end + length,
                _ => return held.min(longest),
            }
        }
    }

    /// How much of the data can be passed on. In a run without an end that is only done
    /// now and then, so that its last part is not searched again for every few bytes.
    fn ready(&self, data: &[u8]) -> usize {
        let held = self.unfinished(data);
        let ready = data.len() - held;
        let endless = held > 0 && self.values.first().is_some_and(|v| held == v.len() * LONGEST);
        if endless && ready < held { 0 } else { ready }
    }
}

/// A compression that is not supported. Its name is the host's to choose, so it is not shown.
pub(crate) struct Unknown;

/// Undoes the compression of an answer.
pub(crate) enum Unpack {
    Gzip(MultiGzDecoder<Vec<u8>>),
    Deflate(ZlibDecoder<Vec<u8>>),
}

impl Unpack {
    /// The right one for an answer. One that is not compressed needs none.
    pub fn of(headers: &HeaderMap) -> Result<Option<Self>, Unknown> {
        let list = |name| {
            let values = headers.get_all(name).iter().map(|v| v.to_str().unwrap_or("?"));
            values.collect::<Vec<_>>().join(",").to_ascii_lowercase()
        };
        let transfer = list(header::TRANSFER_ENCODING);
        if !["", "chunked"].contains(&transfer.trim()) {
            return Err(Unknown);
        }
        let names = list(header::CONTENT_ENCODING);
        let compressed = |n: &&str| !["", "identity", "none", "utf-8", "aws-chunked"].contains(n);
        match names.split(',').map(str::trim).filter(compressed).collect::<Vec<_>>()[..] {
            [] => Ok(None),
            ["gzip" | "x-gzip"] => Ok(Some(Self::Gzip(MultiGzDecoder::new(Vec::new())))),
            ["deflate"] => Ok(Some(Self::Deflate(ZlibDecoder::new(Vec::new())))),
            _ => Err(Unknown),
        }
    }

    fn push(&mut self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Gzip(d) => d.write_all(data).and_then(|()| d.flush()).map(|()| std::mem::take(d.get_mut())),
            Self::Deflate(d) => d.write_all(data).and_then(|()| d.flush()).map(|()| std::mem::take(d.get_mut())),
        }
    }

    fn finish(&mut self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Gzip(d) => d.try_finish().map(|()| std::mem::take(d.get_mut())),
            Self::Deflate(d) => d.try_finish().map(|()| std::mem::take(d.get_mut())),
        }
    }
}

/// A body without the real values. Passes data on as it arrives, except for an
/// end that could be the start of a key.
pub(crate) struct Masked<B> {
    body: B,
    mask: Arc<Mask>,
    unpack: Option<Unpack>,
    /// Compressed data whose turn has not come.
    packed: Bytes,
    held: Vec<u8>,
    /// What came after the last data, while that is on its way.
    last: Option<Frame<Bytes>>,
    done: bool,
}

impl<B> Masked<B> {
    pub fn new(body: B, mask: Arc<Mask>, unpack: Option<Unpack>) -> Self {
        Self { body, mask, unpack, packed: Bytes::new(), held: Vec::new(), last: None, done: false }
    }
}

impl<B: Body<Data = Bytes, Error: Into<BoxError>> + Unpin> Body for Masked<B> {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        loop {
            if this.done {
                return Poll::Ready(this.last.take().map(Ok));
            }
            let next = match this.packed.is_empty() {
                false => Some(Ok(this.packed.split_to(PIECE.min(this.packed.len())))),
                true => {
                    let next = ready!(Pin::new(&mut this.body).poll_frame(context)).transpose().map_err(Into::into)?;
                    next.map(Frame::into_data)
                }
            };
            match next {
                Some(Ok(mut data)) => {
                    match &mut this.unpack {
                        Some(unpack) => {
                            if data.len() > PIECE {
                                this.packed = data.split_off(PIECE);
                            }
                            this.held.extend(unpack.push(&data)?);
                        }
                        None => this.held.extend_from_slice(&data),
                    }
                    let ready = this.mask.ready(&this.held);
                    if ready > 0 {
                        this.mask.cover(&mut this.held);
                        let rest = this.held.split_off(ready);
                        let data = std::mem::replace(&mut this.held, rest);
                        return Poll::Ready(Some(Ok(Frame::data(data.into()))));
                    }
                }
                end => {
                    this.done = true;
                    if let Some(unpack) = &mut this.unpack {
                        this.held.extend(unpack.finish()?);
                    }
                    this.mask.cover(&mut this.held);
                    if let Some(Err(mut frame)) = end {
                        if let Some(trailers) = frame.trailers_mut() {
                            this.mask.headers(trailers);
                        }
                        this.last = Some(frame);
                    }
                    if !this.held.is_empty() {
                        return Poll::Ready(Some(Ok(Frame::data(std::mem::take(&mut this.held).into()))));
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.held.is_empty() && self.last.is_none() && (self.done || self.body.is_end_stream())
    }

    fn size_hint(&self) -> SizeHint {
        let mut hint = SizeHint::new();
        if self.unpack.is_none() {
            let (inner, held) = (self.body.size_hint(), self.held.len() as u64);
            hint.set_lower(inner.lower() + held);
            if let Some(upper) = inner.upper() {
                hint.set_upper(upper + held);
            }
        }
        hint
    }
}

/// A longer message is passed on in parts, which the protocol allows at any time.
const LONG_MESSAGE: usize = 1 << 20;

/// Passes on what a host sends over a WebSocket, without the real values. Ends with an
/// error if it sends anything that cannot be searched.
pub(crate) async fn relay_messages(
    host: &mut (impl AsyncRead + Unpin),
    client: &mut (impl AsyncWrite + Unpin),
    mask: &Mask,
) -> std::io::Result<()> {
    let refuse = |why| Err(std::io::Error::other(why));
    // The parts of the message so far, and how the next part of it has to start.
    let (mut held, mut opcode) = (Vec::new(), 0);
    loop {
        let first = match host.read_u8().await {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            first => first?,
        };
        let (last, reserved, kind) = (first & 0x80, first & 0x70, first & 0x0f);
        let second = host.read_u8().await?;
        let scrambled = second & 0x80 != 0;
        let length = match second & 0x7f {
            126 => host.read_u16().await?.into(),
            127 => host.read_u64().await?,
            n => u64::from(n),
        };
        // Compression was not offered, and only clients scramble what they send.
        if reserved != 0 || scrambled || kind >= 8 && length > 125 {
            return refuse("unexpected WebSocket frame");
        }
        if kind >= 8 {
            let mut data = vec![0; length as usize];
            host.read_exact(&mut data).await?;
            mask.cover(&mut data);
            send(client, first, &data).await?;
            continue;
        }
        if kind != 0 {
            opcode = kind;
        }
        let mut left = length;
        while left > 0 {
            let read = (&mut *host).take(left.min(64 << 10)).read_buf(&mut held).await?;
            if read == 0 {
                return refuse("the message ended early");
            }
            left -= read as u64;
            let ready = if held.len() < LONG_MESSAGE { 0 } else { mask.ready(&held) };
            if ready > 0 {
                mask.cover(&mut held);
                let rest = held.split_off(ready);
                send(client, std::mem::take(&mut opcode), &held).await?;
                held = rest;
            }
        }
        if last != 0 {
            mask.cover(&mut held);
            send(client, 0x80 | std::mem::take(&mut opcode), &held).await?;
            held.clear();
        }
    }
}

async fn send(client: &mut (impl AsyncWrite + Unpin), first: u8, data: &[u8]) -> std::io::Result<()> {
    let mut frame = vec![first];
    match data.len() {
        n @ 0..126 => frame.push(n as u8),
        n @ 126..=0xffff => frame.extend([&[126][..], &(n as u16).to_be_bytes()].concat()),
        n => frame.extend([&[127][..], &(n as u64).to_be_bytes()].concat()),
    }
    frame.extend_from_slice(data);
    client.write_all(&frame).await?;
    client.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use std::collections::VecDeque;
    use std::convert::Infallible;

    struct Parts(VecDeque<Frame<Bytes>>);

    impl Body for Parts {
        type Data = Bytes;
        type Error = Infallible;
        fn poll_frame(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
            Poll::Ready(self.0.pop_front().map(Ok))
        }
    }

    fn mask(values: &[&str]) -> Mask {
        Mask::new(values.iter().map(|v| v.to_string().into()).collect())
    }

    async fn through(parts: Vec<Frame<Bytes>>, values: &[&str]) -> (Vec<String>, Option<HeaderMap>) {
        let mut body = Masked::new(Parts(parts.into()), Arc::new(mask(values)), None);
        let (mut data, mut trailers) = (Vec::new(), None);
        while let Some(Ok(frame)) = body.frame().await {
            match frame.into_data() {
                Ok(d) => data.push(String::from_utf8(d.to_vec()).unwrap()),
                Err(frame) => trailers = frame.into_trailers().ok(),
            }
        }
        (data, trailers)
    }

    #[tokio::test]
    async fn hides_a_value_however_it_is_cut() {
        let text = "a real-key-123 real-real-key-123, real-key-12";
        for size in 1..text.len() {
            let parts = text.as_bytes().chunks(size).map(|c| Frame::data(Bytes::copy_from_slice(c))).collect();
            let (data, _) = through(parts, &["real-key-123"]).await;
            assert_eq!(data.concat(), "a ************ real-************, real-key-12", "{size}");
        }
    }

    #[tokio::test]
    async fn hides_an_encoded_value_however_it_is_cut() {
        // `real-key-123` as base64 after one more character, with a line break; and in hex as JSON.
        let long = "eHh4".repeat(16);
        let inside = [format!("{long}\r\neHJlYWwta2V5LTEyMw== end"), "\\u0037265616c2d6b65792d313233 end".into()];
        for text in inside {
            for size in 1..text.len() {
                let parts = text.as_bytes().chunks(size).map(|c| Frame::data(Bytes::copy_from_slice(c))).collect();
                let shown = through(parts, &["real-key-123"]).await.0.concat();
                assert!(shown.contains(&"*".repeat(16)) && shown.ends_with(" end"), "{size}: {shown}");
                assert_eq!(shown.len(), text.len());
            }
        }
    }

    #[test]
    fn leaves_other_data_alone() {
        let mut data: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let before = data.clone();
        assert!(!mask(&["real-key-123"]).cover(&mut data) && data == before);
    }

    #[tokio::test]
    async fn passes_events_on_at_once_and_masks_trailers() {
        let mut trailers = HeaderMap::new();
        trailers.insert("x-end", HeaderValue::from_static("<real-key-123>"));
        let parts = ["data: 1\n\n", "data: rea", "l\n\n", "real"].map(|t| Frame::data(Bytes::from(t)));
        let parts = parts.into_iter().chain([Frame::trailers(trailers)]).collect();
        let (data, trailers) = through(parts, &["real-key-123"]).await;
        assert_eq!(data, ["data: 1\n\n", "data: ", "real\n\n", "real"]);
        assert_eq!(trailers.unwrap()["x-end"], "<************>");
    }

    #[test]
    fn waiting_does_not_tell_whether_a_guess_is_right() {
        let mask = mask(&["real-key-123"]);
        for (right, wrong) in [("a real-k", "a fake-k"), ("real-key-12", "real-key-1x"), ("r", "x")] {
            assert_eq!(mask.unfinished(right.as_bytes()), mask.unfinished(wrong.as_bytes()));
        }
        for text in ["data: {\"a\":1}\n\n", "[{\"a\":\"real\"}", "a word "] {
            assert_eq!(mask.unfinished(text.as_bytes()), 0, "{text:?} is passed on at once");
        }
    }

    #[test]
    fn a_longer_value_goes_first() {
        let mut data = b"abcdefgh-1 abcdefgh".to_vec();
        assert!(mask(&["abcdefgh", "abcdefgh-1"]).cover(&mut data));
        assert_eq!(data, b"********** ********");
        assert!(!mask(&[]).cover(&mut data));
    }
}
