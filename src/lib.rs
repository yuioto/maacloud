//! End-to-end command authentication for MaaCloud.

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
    ticket.validate(ticket.issued)?;
    ensure!(body.len() <= MAX_BODY, "command too large");
    let (ct, key) = target.encapsulate();
    let mut wire = DOMAIN.to_vec();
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
pub fn open(
    trusted: &VerifyingKey<MlDsa65>,
    recipient: &DecapsulationKey,
    now: u64,
    wire: &[u8],
) -> Result<(Ticket, Vec<u8>)> {
    let min = DOMAIN.len() + HEADER + KEM + 16 + SIG;
    ensure!(
        (min..=min + MAX_BODY).contains(&wire.len()) && wire.starts_with(DOMAIN),
        "invalid command framing"
    );
    let (signed, sig) = wire.split_at(wire.len() - SIG);
    let sig = Signature::try_from(sig).map_err(|_| anyhow!("invalid signature encoding"))?;
    trusted
        .verify(signed, &sig)
        .map_err(|_| anyhow!("untrusted command"))?;
    let fields = &signed[DOMAIN.len()..];
    let ticket = Ticket {
        id: fields[..16].try_into()?,
        issued: u64::from_be_bytes(fields[16..24].try_into()?),
        expires: u64::from_be_bytes(fields[24..32].try_into()?),
    };
    ticket.validate(now)?;
    let ct = Ciphertext::try_from(&fields[HEADER..HEADER + KEM])?;
    let key = recipient.decapsulate(&ct);
    let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow!("invalid key"))?;
    let (aad, msg) = signed.split_at(DOMAIN.len() + HEADER + KEM);
    let body = cipher
        .decrypt(&Nonce::default(), Payload { msg, aad })
        .map_err(|_| anyhow!("decryption failed"))?;
    Ok((ticket, body))
}
