//! End-to-end command authentication for MaaCloud.
pub mod inbox;
pub mod native;

use anyhow::{Result, anyhow, ensure};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use ml_dsa::{MlDsa65, Signature, Signer, SigningKey, Verifier, VerifyingKey};
use ml_kem::{
    kem::{Decapsulate, Encapsulate},
    ml_kem_768::{Ciphertext, DecapsulationKey, EncapsulationKey},
};

const DOMAIN: &[u8] = b"maacloud/command/v1\0";
const RESULT: &[u8] = b"maacloud/result/v1\0";
const MAX_BODY: usize = 1024 * 1024;
const SIG: usize = 3309;
const KEM: usize = 1088;
const HEADER: usize = 16 + 8 + 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub id: [u8; 16],
    pub issued: u64,
    pub expires: u64,
}

impl Ticket {
    fn validate(self, now: u64) -> Result<()> {
        ensure!(
            self.issued <= now && now < self.expires && self.expires - self.issued <= 60,
            "invalid command lifetime"
        );
        Ok(())
    }
}

/// One fresh ML-KEM shared key per message, used exactly once.
pub fn seal(
    sender: &SigningKey<MlDsa65>,
    target: &EncapsulationKey,
    ticket: Ticket,
    body: &[u8],
) -> Result<Vec<u8>> {
    encrypt(DOMAIN, sender, target, ticket, body)
}

pub fn seal_result(
    sender: &SigningKey<MlDsa65>,
    target: &EncapsulationKey,
    ticket: Ticket,
    body: &[u8],
) -> Result<Vec<u8>> {
    encrypt(RESULT, sender, target, ticket, body)
}

fn encrypt(
    domain: &[u8],
    sender: &SigningKey<MlDsa65>,
    target: &EncapsulationKey,
    ticket: Ticket,
    body: &[u8],
) -> Result<Vec<u8>> {
    ticket.validate(ticket.issued)?;
    ensure!(body.len() <= MAX_BODY, "command too large");
    let (ct, key) = target.encapsulate();
    let mut wire = domain.to_vec();
    wire.extend(ticket.id);
    wire.extend(ticket.issued.to_be_bytes());
    wire.extend(ticket.expires.to_be_bytes());
    wire.extend_from_slice(&ct);
    let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow!("invalid key"))?;
    let data = cipher
        .encrypt(
            &Nonce::default(),
            Payload {
                msg: body,
                aad: &wire,
            },
        )
        .map_err(|_| anyhow!("encryption failed"))?;
    wire.extend(data);
    let sig: Signature<MlDsa65> = sender
        .try_sign(&wire)
        .map_err(|_| anyhow!("signing failed"))?;
    wire.extend_from_slice(&sig.encode());
    Ok(wire)
}

/// Caller supplies a locally pinned signer and must durably claim the ticket before dispatch.
fn open(
    trusted: &VerifyingKey<MlDsa65>,
    recipient: &DecapsulationKey,
    now: u64,
    wire: &[u8],
) -> Result<(Ticket, Vec<u8>)> {
    decrypt(DOMAIN, trusted, recipient, now, wire)
}

pub fn open_result(
    trusted: &VerifyingKey<MlDsa65>,
    recipient: &DecapsulationKey,
    expected: Ticket,
    now: u64,
    wire: &[u8],
) -> Result<Vec<u8>> {
    let (ticket, data) = decrypt(RESULT, trusted, recipient, now, wire)?;
    ensure!(ticket == expected, "unexpected result ticket");
    Ok(data)
}

fn decrypt(
    domain: &[u8],
    trusted: &VerifyingKey<MlDsa65>,
    recipient: &DecapsulationKey,
    now: u64,
    wire: &[u8],
) -> Result<(Ticket, Vec<u8>)> {
    let min = domain.len() + HEADER + KEM + 16 + SIG;
    ensure!(
        (min..=min + MAX_BODY).contains(&wire.len()) && wire.starts_with(domain),
        "invalid command framing"
    );
    let (signed, sig) = wire.split_at(wire.len() - SIG);
    let sig = Signature::try_from(sig).map_err(|_| anyhow!("invalid signature encoding"))?;
    trusted
        .verify(signed, &sig)
        .map_err(|_| anyhow!("untrusted command"))?;
    let fields = &signed[domain.len()..];
    let ticket = Ticket {
        id: fields[..16].try_into()?,
        issued: u64::from_be_bytes(fields[16..24].try_into()?),
        expires: u64::from_be_bytes(fields[24..32].try_into()?),
    };
    ticket.validate(now)?;
    let ct = Ciphertext::try_from(&fields[HEADER..HEADER + KEM])?;
    let key = recipient.decapsulate(&ct);
    let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow!("invalid key"))?;
    let (aad, msg) = signed.split_at(domain.len() + HEADER + KEM);
    let body = cipher
        .decrypt(&Nonce::default(), Payload { msg, aad })
        .map_err(|_| anyhow!("decryption failed"))?;
    Ok((ticket, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ml_dsa::{Generate, Keypair};
    use ml_kem::{MlKem768, kem::Kem};

    #[test]
    fn authenticated_roundtrip() {
        let sk = SigningKey::<MlDsa65>::generate();
        let vk = sk.verifying_key();
        let (dk, ek) = MlKem768::generate_keypair();
        let ticket = Ticket {
            id: [1; 16],
            issued: 100,
            expires: 160,
        };
        let data = b"mock task";
        let wire = seal(&sk, &ek, ticket, data).unwrap();
        let reply = seal_result(&sk, &ek, ticket, b"ok").unwrap();
        assert_eq!(open_result(&vk, &dk, ticket, 100, &reply).unwrap(), b"ok");
        assert!(
            open_result(
                &vk,
                &dk,
                Ticket {
                    id: [2; 16],
                    ..ticket
                },
                100,
                &reply
            )
            .is_err()
        );
        assert!(open(&vk, &dk, 100, &reply).is_err());
        assert!(open_result(&vk, &dk, ticket, 100, &wire).is_err());
        assert_ne!(wire, seal(&sk, &ek, ticket, data).unwrap());
        assert_eq!(open(&vk, &dk, 100, &wire).unwrap(), (ticket, data.to_vec()));
        for time in [99, 160, u64::MAX] {
            assert!(open(&vk, &dk, time, &wire).is_err());
        }
        let other = SigningKey::<MlDsa65>::generate();
        assert!(open(&other.verifying_key(), &dk, 120, &wire).is_err());
        assert!(open(&vk, &MlKem768::generate_keypair().0, 120, &wire).is_err());
        for offset in [
            0,
            DOMAIN.len(),
            DOMAIN.len() + HEADER,
            wire.len() - SIG - 1,
            wire.len() - 1,
        ] {
            let mut corrupted = wire.clone();
            corrupted[offset] ^= 1;
            assert!(open(&vk, &dk, 120, &corrupted).is_err());
        }
        assert!(open(&vk, &dk, 120, &[]).is_err());
        assert!(
            seal(
                &sk,
                &ek,
                Ticket {
                    expires: 161,
                    ..ticket
                },
                data
            )
            .is_err()
        );
    }
}
pub mod agent;
pub mod fleet;
pub mod http;
pub mod identity;
pub mod mcp;
mod media;
pub mod queue;
pub mod responder;
pub mod runner;
mod schedule;
mod templates;
pub mod ui;
