//! What a passkey says, checked. Nothing here stores anything or knows people.
//!
//! Follows WebAuthn Level 3, sections 7.1 and 7.2. Strimi asks for no
//! attestation, so whatever statement comes with a new key is not looked at.

use ciborium::Value as Cbor;
use ed25519_dalek::VerifyingKey as Ed25519Key;
use p256::ecdsa::{
    Signature as EcdsaSignature, VerifyingKey as EcdsaKey, signature::Verifier as _,
};
use rsa::{BoxedUint, PublicKey as RsaKey, pkcs1v15};
use serde::Deserialize;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::util::{decode, encode, sha256};

pub const ES256: i64 = -7;
pub const EDDSA: i64 = -8;
pub const RS256: i64 = -257;

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const BACKUP_ELIGIBLE: u8 = 0x08;
const BACKED_UP: u8 = 0x10;
const HAS_CREDENTIAL: u8 = 0x40;
const HAS_EXTENSIONS: u8 = 0x80;
const MAX_CREDENTIAL_ID: usize = 1023;

/// Says which check failed. For logs and tests: people only hear that it did not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("passkey check failed: {0}")]
pub struct Invalid(pub &'static str);

type Checked<T> = std::result::Result<T, Invalid>;

/// The site a passkey belongs to.
#[derive(Clone, Debug)]
pub struct RelyingParty {
    pub id: String,
    pub origin: String,
}

/// What `navigator.credentials.create` answers, as `toJSON` writes it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub id: String,
    pub raw_id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub response: AttestationResponse,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttestationResponse {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    pub attestation_object: String,
}

/// What `navigator.credentials.get` answers.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assertion {
    pub id: String,
    pub raw_id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub response: AssertionResponse,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionResponse {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    pub authenticator_data: String,
    pub signature: String,
    pub user_handle: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCredential {
    pub id: String,
    pub public_key_cose: Vec<u8>,
    pub sign_count: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
}

pub fn verify_registration(
    site: &RelyingParty,
    challenge: &str,
    answer: &Registration,
) -> Checked<NewCredential> {
    let raw_id = credential_id(&answer.id, answer.raw_id.as_deref(), &answer.kind)?;
    let client_data = bytes(&answer.response.client_data_json)?;
    check_client_data(site, challenge, "webauthn.create", &client_data)?;

    let object = bytes(&answer.response.attestation_object)?;
    let object = whole_cbor(&object)?;
    let auth_data = text_entry(&object, "authData")
        .and_then(Cbor::as_bytes)
        .ok_or(Invalid("no authenticator data"))?;
    let data = AuthenticatorData::parse(site, auth_data)?;
    let (id, public_key) = data.credential.ok_or(Invalid("no credential"))?;
    if id != raw_id {
        return Err(Invalid("two credential ids"));
    }
    // One that cannot be read now could never sign anybody in.
    PublicKey::parse(public_key)?;
    Ok(NewCredential {
        id: encode(id),
        public_key_cose: public_key.to_vec(),
        sign_count: data.sign_count,
    })
}

/// Checks one sign in against the key and count that were kept, and returns
/// the new count.
pub fn verify_assertion(
    site: &RelyingParty,
    challenge: &str,
    answer: &Assertion,
    public_key_cose: &[u8],
    sign_count: u32,
) -> Checked<u32> {
    credential_id(&answer.id, answer.raw_id.as_deref(), &answer.kind)?;
    let client_data = bytes(&answer.response.client_data_json)?;
    check_client_data(site, challenge, "webauthn.get", &client_data)?;

    let mut signed = bytes(&answer.response.authenticator_data)?;
    let new_count = AuthenticatorData::parse(site, &signed)?.sign_count;
    signed.extend(sha256(&client_data));
    let signature = bytes(&answer.response.signature)?;
    PublicKey::parse(public_key_cose)?.verify(&signed, &signature)?;

    // Synced passkeys always say zero. Any other count that does not go up
    // means that two copies of the key are in use.
    if (sign_count > 0 || new_count > 0) && new_count <= sign_count {
        return Err(Invalid("sign count went back"));
    }
    Ok(new_count)
}

fn bytes(text: &str) -> Checked<Vec<u8>> {
    decode(text.trim_end_matches('=')).ok_or(Invalid("not base64url"))
}

fn credential_id(id: &str, raw_id: Option<&str>, kind: &str) -> Checked<Vec<u8>> {
    if kind != "public-key" {
        return Err(Invalid("not a public key"));
    }
    if raw_id.is_some_and(|raw| raw != id) {
        return Err(Invalid("two credential ids"));
    }
    bytes(id)
}

fn check_client_data(site: &RelyingParty, challenge: &str, kind: &str, raw: &[u8]) -> Checked<()> {
    let data: ClientData = serde_json::from_slice(raw).map_err(|_| Invalid("client data"))?;
    if data.kind != kind {
        return Err(Invalid("wrong ceremony"));
    }
    if !bool::from(data.challenge.as_bytes().ct_eq(challenge.as_bytes())) {
        return Err(Invalid("wrong challenge"));
    }
    if data.origin != site.origin || data.cross_origin {
        return Err(Invalid("wrong origin"));
    }
    Ok(())
}

struct AuthenticatorData<'a> {
    sign_count: u32,
    /// The id of a new credential, and its key as it was written.
    credential: Option<(&'a [u8], &'a [u8])>,
}

impl<'a> AuthenticatorData<'a> {
    fn parse(site: &RelyingParty, data: &'a [u8]) -> Checked<Self> {
        const SHORT: Invalid = Invalid("authenticator data is too short");
        let (site_hash, rest) = data.split_at_checked(32).ok_or(SHORT)?;
        let (flags, rest) = rest.split_first().ok_or(SHORT)?;
        let (count, mut rest) = rest.split_first_chunk::<4>().ok_or(SHORT)?;
        if site_hash != sha256(site.id.as_bytes()) {
            return Err(Invalid("wrong site"));
        }
        if flags & USER_PRESENT == 0 {
            return Err(Invalid("nobody was there"));
        }
        if flags & USER_VERIFIED == 0 {
            return Err(Invalid("nobody was recognised"));
        }
        if flags & BACKED_UP != 0 && flags & BACKUP_ELIGIBLE == 0 {
            return Err(Invalid("backup flags disagree"));
        }
        let mut credential = None;
        if flags & HAS_CREDENTIAL != 0 {
            // Which model of authenticator made it does not matter here.
            let (_, after) = rest.split_at_checked(16).ok_or(SHORT)?;
            let (length, after) = after.split_first_chunk::<2>().ok_or(SHORT)?;
            let length = usize::from(u16::from_be_bytes(*length));
            if length == 0 || length > MAX_CREDENTIAL_ID {
                return Err(Invalid("credential id length"));
            }
            let (id, after) = after.split_at_checked(length).ok_or(SHORT)?;
            let (_, after_key) = one_cbor(after)?;
            credential = Some((id, &after[..after.len() - after_key.len()]));
            rest = after_key;
        }
        if flags & HAS_EXTENSIONS != 0 {
            (_, rest) = one_cbor(rest)?;
        }
        if !rest.is_empty() {
            return Err(Invalid("spare authenticator data"));
        }
        Ok(Self {
            sign_count: u32::from_be_bytes(*count),
            credential,
        })
    }
}

/// Reads one value and returns what comes after it.
fn one_cbor(mut data: &[u8]) -> Checked<(Cbor, &[u8])> {
    let value = ciborium::from_reader(&mut data).map_err(|_| Invalid("not CBOR"))?;
    Ok((value, data))
}

fn whole_cbor(data: &[u8]) -> Checked<Cbor> {
    match one_cbor(data)? {
        (value, []) => Ok(value),
        _ => Err(Invalid("spare CBOR")),
    }
}

fn text_entry<'a>(map: &'a Cbor, name: &str) -> Option<&'a Cbor> {
    let mut entries = map.as_map()?.iter();
    Some(&entries.find(|(key, _)| key.as_text() == Some(name))?.1)
}

enum PublicKey {
    Es256(EcdsaKey),
    EdDsa(Ed25519Key),
    Rs256(pkcs1v15::VerifyingKey<Sha256>),
}

impl PublicKey {
    /// Reads a `COSE_Key` map of RFC 9053.
    fn parse(cose: &[u8]) -> Checked<Self> {
        const BAD_KEY: Invalid = Invalid("bad public key");
        let map = whole_cbor(cose)?;
        let map = map.as_map().ok_or(BAD_KEY)?;
        let entry = |label: i64| {
            let mut entries = map.iter();
            let (_, value) = entries.find(|(key, _)| integer(key) == Some(label))?;
            Some(value)
        };
        let number = |label| entry(label).and_then(integer);
        let raw = |label| entry(label).and_then(Cbor::as_bytes).ok_or(BAD_KEY);
        let field = |label| <[u8; 32]>::try_from(raw(label)?.as_slice()).map_err(|_| BAD_KEY);
        match (number(1), number(3)) {
            (Some(2), Some(ES256)) if number(-1) == Some(1) => {
                let point = [&[4][..], &field(-2)?, &field(-3)?].concat();
                let key = EcdsaKey::from_sec1_bytes(&point).map_err(|_| BAD_KEY)?;
                Ok(Self::Es256(key))
            }
            (Some(1), Some(EDDSA)) if number(-1) == Some(6) => {
                let key = Ed25519Key::from_bytes(&field(-2)?).map_err(|_| BAD_KEY)?;
                Ok(Self::EdDsa(key))
            }
            (Some(3), Some(RS256)) => {
                let (n, e) = (raw(-1)?, raw(-2)?);
                // Checking a signature takes longer the larger the key is.
                if !(256..=512).contains(&n.len()) || e.len() > 4 {
                    return Err(BAD_KEY);
                }
                let number = BoxedUint::from_be_slice_vartime;
                let key = RsaKey::new(number(n), number(e)).map_err(|_| BAD_KEY)?;
                Ok(Self::Rs256(pkcs1v15::VerifyingKey::new(key)))
            }
            _ => Err(Invalid("unknown kind of key")),
        }
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> Checked<()> {
        const BAD_SIGNATURE: Invalid = Invalid("bad signature");
        match self {
            Self::Es256(key) => EcdsaSignature::from_der(signature)
                .and_then(|signature| key.verify(message, &signature))
                .map_err(|_| BAD_SIGNATURE),
            Self::EdDsa(key) => ed25519_dalek::Signature::from_slice(signature)
                .and_then(|signature| key.verify_strict(message, &signature))
                .map_err(|_| BAD_SIGNATURE),
            Self::Rs256(key) => pkcs1v15::Signature::try_from(signature)
                .and_then(|signature| key.verify(message, &signature))
                .map_err(|_| BAD_SIGNATURE),
        }
    }
}

/// Whether a stored key is one that somebody can sign in with.
pub fn is_usable_key(cose: &[u8]) -> bool {
    PublicKey::parse(cose).is_ok()
}

fn integer(value: &Cbor) -> Option<i64> {
    i64::try_from(value.as_integer()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{SigningKey, signature::Signer};

    // Made with OpenSSL, for a client and authenticator data as built below.
    const RSA_MODULUS: &str = "18un_niYmB8YRobz2zNH6elO1YCLYBoh00S8NoIv0iF_6gt3AhIC-p8Qcp5bGP_Kul24mMONO1VHeiiQjGb-\
        Dc5qAp1bR5L3d4L27fSk8I2rm8krRhWRD7M0RNz28c3e2nNQddOx4yeTVlG1QDligE1seYCnkNi74iCnLckV\
        C69UAqOnRitZE4m-Jg8Khz1L3vJLpvp58zKuT-\
        8FRP0lUGpyTR_1fD_hdxQnlw1BzbxAkic5CFfk7kZO36iyMeUuZs_wrLtn35WdVea_Yfzf_1IyzAqd4CbPn5\
        uWMMvi-36n_7yKYUsRZiuymYZgZgH-PAmYgBkD4AufewRgvVaE8w";
    const RSA_SIGNATURE: &str = "msnEl3qFtG1kz5jgAQDNJueZF3XumE-Ssrpi5Va7I_FpVx53idJtKNO7Jipga1yPNUrh_ZymntzfCc2CNBLE\
        Nq0NZo2tdjCGIFq7SVwz7Ew4LoG92AkZT2hkH0deYz5AtOpWB5x1rCP8mvWnvKXSDZshqNrwoepFgFSAgkeq\
        YwwTLJAl4kbR0piFi7cBMRjB2ar2lcASdc1rPnfLmMPLztqrGb8uR_bnVFeErLaO7kT1vOdRNs1aIjTT7vY4\
        cUYdr02CcIlcBce8LfYf7E_IIuHNPUjM5PrRgEMlTdh2CMFSvrDTo2qno4mXOB5joGnlhVxIHRbRDSNUujaW\
        wyV0Bg";
    const ED25519_POINT: &str = "QARveYpVNkM8pd_0RqQrQDZ0Fxma1YuGtkd58wPVN5w";
    const ED25519_SIGNATURE: &str = "22pDzSs2BaMIivRqN8LxZ6uUXyw4jSO5LmKOEzuawXWoiH0RYb2W6MQsQkDe63ykpco4wY56jHsGRQugQUCo\
        CQ";

    const CHALLENGE: &str = "Y2hhbGxlbmdl";

    fn site() -> RelyingParty {
        RelyingParty {
            id: "watch.example".into(),
            origin: "https://watch.example".into(),
        }
    }

    fn client_data(kind: &str) -> Vec<u8> {
        format!(r#"{{"type":"{kind}","challenge":"{CHALLENGE}","origin":"https://watch.example"}}"#)
            .into_bytes()
    }

    fn authenticator_data(flags: u8, rest: &[u8]) -> Vec<u8> {
        [&sha256(b"watch.example")[..], &[flags, 0, 0, 0, 0], rest].concat()
    }

    fn assertion(flags: u8, signature: &[u8]) -> Assertion {
        Assertion {
            id: "AAAA".into(),
            raw_id: None,
            kind: "public-key".into(),
            response: AssertionResponse {
                client_data_json: encode(&client_data("webauthn.get")),
                authenticator_data: encode(&authenticator_data(flags, &[])),
                signature: encode(signature),
                user_handle: None,
            },
        }
    }

    fn cose(entries: Vec<(i64, Cbor)>) -> Vec<u8> {
        let entries = entries
            .into_iter()
            .map(|(label, value)| (label.into(), value));
        let mut out = Vec::new();
        ciborium::into_writer(&Cbor::Map(entries.collect()), &mut out).unwrap();
        out
    }

    fn rsa_key(modulus: Vec<u8>) -> Vec<u8> {
        cose(vec![
            (1, 3.into()),
            (3, RS256.into()),
            (-1, Cbor::Bytes(modulus)),
            (-2, Cbor::Bytes(vec![1, 0, 1])),
        ])
    }

    fn check(signature: &[u8], key: &[u8]) -> Checked<u32> {
        verify_assertion(&site(), CHALLENGE, &assertion(5, signature), key, 0)
    }

    #[test]
    fn rsa_and_ed25519_keys_sign_in() {
        let rsa = rsa_key(decode(RSA_MODULUS).unwrap());
        let ed25519 = cose(vec![
            (1, 1.into()),
            (3, EDDSA.into()),
            (-1, 6.into()),
            (-2, Cbor::Bytes(decode(ED25519_POINT).unwrap())),
        ]);
        for (key, signature) in [(rsa, RSA_SIGNATURE), (ed25519, ED25519_SIGNATURE)] {
            let mut signature = decode(signature).unwrap();
            assert_eq!(check(&signature, &key), Ok(0));
            signature[9] ^= 1;
            assert_eq!(check(&signature, &key), Err(Invalid("bad signature")));
        }
        assert!(
            !is_usable_key(&rsa_key(vec![0xff; 128])),
            "too short to be safe"
        );
    }

    fn p256_key() -> (SigningKey, Vec<u8>) {
        let key = SigningKey::from_slice(&[3; 32]).unwrap();
        let point = key.verifying_key().to_sec1_point(false);
        let point = point.as_bytes();
        let public = cose(vec![
            (1, 2.into()),
            (3, ES256.into()),
            (-1, 1.into()),
            (-2, Cbor::Bytes(point[1..33].to_vec())),
            (-3, Cbor::Bytes(point[33..].to_vec())),
        ]);
        (key, public)
    }

    /// Phones do not care which of the two forms of a signature they write.
    #[test]
    fn both_forms_of_a_p256_signature_count() {
        let (key, public) = p256_key();
        let data = authenticator_data(5, &[]);
        let signed = [data, sha256(&client_data("webauthn.get"))].concat();
        let signature: EcdsaSignature = key.sign(&signed);
        let (r, s) = signature.split_scalars();
        let other = EcdsaSignature::from_scalars(r, -s).unwrap();
        assert_ne!(signature, other);
        for signature in [signature, other] {
            assert_eq!(check(signature.to_der().as_bytes(), &public), Ok(0));
            // The bare form belongs to other protocols.
            assert!(check(&signature.to_bytes(), &public).is_err());
        }
    }

    #[test]
    fn a_new_key_is_read_to_the_byte() {
        let (_, public) = p256_key();
        let credential = |id: &[u8], rest: &[u8]| {
            let length = u16::try_from(id.len()).unwrap().to_be_bytes();
            [&[0; 16][..], &length, id, &public, rest].concat()
        };
        let register = |flags: u8, rest: &[u8]| {
            let data = authenticator_data(flags, rest);
            let object = Cbor::Map(vec![(Cbor::Text("authData".into()), Cbor::Bytes(data))]);
            let mut attestation = Vec::new();
            ciborium::into_writer(&object, &mut attestation).unwrap();
            let answer = Registration {
                id: encode(b"id"),
                raw_id: Some(encode(b"id")),
                kind: "public-key".into(),
                response: AttestationResponse {
                    client_data_json: encode(&client_data("webauthn.create")),
                    attestation_object: encode(&attestation),
                },
            };
            verify_registration(&site(), CHALLENGE, &answer)
        };
        let expected = NewCredential {
            id: encode(b"id"),
            public_key_cose: public.clone(),
            sign_count: 0,
        };
        assert_eq!(
            register(0x45, &credential(b"id", &[])).as_ref(),
            Ok(&expected)
        );
        // An empty map of extensions after the key, on a synced passkey.
        assert_eq!(register(0xdd, &credential(b"id", &[0xa0])), Ok(expected));

        let whole = credential(b"id", &[]);
        for (flags, rest, reason) in [
            (0x44, whole.clone(), "nobody was there"),
            (0x41, whole.clone(), "nobody was recognised"),
            (0x55, whole.clone(), "backup flags disagree"),
            (0x05, Vec::new(), "no credential"),
            (0x45, credential(b"id", &[0]), "spare authenticator data"),
            (0x45, credential(b"no", &[]), "two credential ids"),
            (0x45, credential(b"", &[]), "credential id length"),
            (
                0x45,
                whole[..17].to_vec(),
                "authenticator data is too short",
            ),
            (0x45, whole[..60].to_vec(), "not CBOR"),
        ] {
            assert_eq!(register(flags, &rest), Err(Invalid(reason)), "{reason}");
        }
    }
}
