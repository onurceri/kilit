//! Checks that Windows Hello signed our challenge after verifying the human.

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents, UnparsedPublicKey,
};
use base64::prelude::*;
use kilit_protocol::Proof;
use std::collections::BTreeMap;

const PRESENT_AND_VERIFIED: u8 = 0b101;

pub fn verify(relying_party: &str, public_key: &[u8], challenge: &[u8], proof: &Proof) -> bool {
    check(relying_party, public_key, challenge, proof).is_some()
}

fn check(relying_party: &str, public_key: &[u8], challenge: &[u8], proof: &Proof) -> Option<()> {
    let client: serde_json::Value = serde_json::from_slice(&proof.client_data).ok()?;
    let signed_challenge = BASE64_URL_SAFE_NO_PAD.decode(client["challenge"].as_str()?).ok()?;
    let data = &proof.authenticator_data;
    let right = client["type"] == "webauthn.get"
        && signed_challenge == challenge
        && data.get(..32)? == digest(&SHA256, relying_party.as_bytes()).as_ref()
        && data.get(32)? & PRESENT_AND_VERIFIED == PRESENT_AND_VERIFIED;
    if !right {
        return None;
    }
    let message = [data.as_slice(), digest(&SHA256, &proof.client_data).as_ref()].concat();
    let key = cose_key(public_key)?;
    match key.get(&3)? {
        Value::Int(-7) => {
            let (x, y) = (key.get(&-2)?.bytes()?, key.get(&-3)?.bytes()?);
            let point = [&[4], x, y].concat();
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point).verify(&message, &proof.signature).ok()
        }
        Value::Int(-257) => {
            let (n, e) = (key.get(&-1)?.bytes()?, key.get(&-2)?.bytes()?);
            RsaPublicKeyComponents { n, e }.verify(&RSA_PKCS1_2048_8192_SHA256, &message, &proof.signature).ok()
        }
        _ => None,
    }
}

enum Value<'a> {
    Int(i64),
    Bytes(&'a [u8]),
}

impl<'a> Value<'a> {
    fn bytes(&self) -> Option<&'a [u8]> {
        if let Value::Bytes(b) = self { Some(b) } else { None }
    }
}

/// Reads the only CBOR shape that COSE keys use: a map from integers to
/// integers and byte strings. Ignores what follows it.
fn cose_key(mut data: &[u8]) -> Option<BTreeMap<i64, Value<'_>>> {
    let (5, count) = head(&mut data)? else { return None };
    let mut map = BTreeMap::new();
    for _ in 0..count {
        let Value::Int(key) = value(&mut data)? else { return None };
        map.insert(key, value(&mut data)?);
    }
    Some(map)
}

fn value<'a>(data: &mut &'a [u8]) -> Option<Value<'a>> {
    let (kind, n) = head(data)?;
    match kind {
        0 => Some(Value::Int(n)),
        1 => Some(Value::Int(-1 - n)),
        2 => data.split_off(..usize::try_from(n).ok()?).map(Value::Bytes),
        _ => None,
    }
}

fn head(data: &mut &[u8]) -> Option<(u8, i64)> {
    let first = *data.split_off_first()?;
    let n = match first & 31 {
        n @ 0..=23 => n.into(),
        24 => (*data.split_off_first()?).into(),
        25 => u16::from_be_bytes(data.split_off(..2)?.try_into().ok()?).into(),
        _ => return None,
    };
    Some((first >> 5, n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

    #[test]
    fn accepts_only_a_verified_human_and_this_challenge() {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        let point = pair.public_key().as_ref();
        let cose =
            [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32], &point[1..33], &[0x22, 0x58, 32], &point[33..]].concat();
        let sign = |rp: &str, flags: u8, kind: &str| {
            let client_data = format!(r#"{{"type":"{kind}","challenge":"{}"}}"#, BASE64_URL_SAFE_NO_PAD.encode(b"now"));
            let authenticator_data = [digest(&SHA256, rp.as_bytes()).as_ref(), &[flags, 0, 0, 0, 1]].concat();
            let message = [&authenticator_data, digest(&SHA256, client_data.as_bytes()).as_ref()].concat();
            let signature = pair.sign(&random, &message).unwrap().as_ref().to_vec();
            Proof { authenticator_data, client_data: client_data.into(), signature }
        };
        let good = sign("rp", 5, "webauthn.get");
        assert!(verify("rp", &cose, b"now", &good));
        assert!(!verify("rp", &cose, b"later", &good), "replayed");
        assert!(!verify("other", &cose, b"now", &good));
        assert!(!verify("rp", &cose, b"now", &sign("rp", 1, "webauthn.get")), "human not verified");
        assert!(!verify("rp", &cose, b"now", &sign("rp", 5, "webauthn.create")));
        let mut forged = sign("rp", 5, "webauthn.get");
        *forged.signature.last_mut().unwrap() ^= 1;
        assert!(!verify("rp", &cose, b"now", &forged));
        assert!(!verify("rp", &cose, b"now", &Proof::default()));
        assert!(!verify("rp", &cose[..20], b"now", &good));
    }
}
