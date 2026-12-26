//! Offline provisioning. Only hashed transport credentials go to the relay.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ml_dsa::{Keypair, MlDsa65, SigningKey, VerifyingKey};
use ml_kem::{DecapsulationKey768 as DK, EncapsulationKey768 as EK, kem::KeyExport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("{e}"))?;
    Ok(bytes)
}
pub fn encode(data: impl AsRef<[u8]>) -> String {
    B64.encode(data)
}
pub fn digest(data: &str) -> String {
    encode(Sha256::digest(data.as_bytes()))
}
pub fn valid(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
pub fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().with_context(|| format!("missing {k}"))
}
pub fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
pub fn private(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.create_new(true).write(true).open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}
fn pair() -> Result<(Value, Value)> {
    let sign = random::<32>()?;
    let kem = random::<64>()?;
    let sk = SigningKey::<MlDsa65>::from_seed(&sign.into());
    let dk = DK::from_seed(kem.into());
    Ok((
        json!({"sign":encode(sign),"kem":encode(kem)}),
        json!({"verify":encode(sk.verifying_key().encode()),"encrypt":encode(dk.encapsulation_key().to_bytes())}),
    ))
}
pub fn provision(root: &Path, node: &str) -> Result<()> {
    ensure!(valid(node), "invalid node name");
    let path = |role: &str| root.join(role).join(format!("{node}.secret.json"));
    for role in ["client", "agent", "relay"] {
        fs::create_dir_all(root.join(role))?;
        ensure!(!path(role).exists(), "node already exists");
    }
    let (client, cp) = pair()?;
    let (agent, ap) = pair()?;
    let mut relay = json!({"node":node});
    for (role, secret, peer) in [("client", client, ap), ("agent", agent, cp)] {
        let token = encode(random::<32>()?);
        relay[role] = digest(&token).into();
        let profile = json!({"role":role,"node":node,"token":token,"secret":secret,"peer":peer});
        private(&path(role), &serde_json::to_vec_pretty(&profile)?)?;
    }
    private(&path("relay"), &serde_json::to_vec_pretty(&relay)?)
}

pub(crate) const DELEGATES: [&str; 2] = ["assistant", "responder"];

/// Offline enrollment. Installing the public pin on the node is the grant.
pub fn grant(root: &Path, node: &str, role: &str) -> Result<()> {
    ensure!(
        valid(node) && (DELEGATES.contains(&role) || role == "fleet"),
        "invalid grant"
    );
    let name = format!("{node}.secret.json");
    let owner = read(&root.join("client").join(&name))?;
    ensure!(
        owner["node"] == node && owner["role"] == "client",
        "wrong owner"
    );
    Peer::parse(&owner["peer"])?;
    let path = root.join(role).join(&name);
    let relay = root
        .join("relay")
        .join(format!("{node}.{role}.secret.json"));
    if role == "fleet" {
        // A capacity reader only sees a demand bit. It cannot even fetch
        // encrypted packets, sign a task or register a wake time.
        ensure!(
            !path.try_exists()? && !relay.try_exists()?,
            "grant already exists"
        );
        fs::create_dir_all(root.join(role))?;
        fs::create_dir_all(root.join("relay"))?;
        let token = encode(random::<32>()?);
        private(
            &path,
            &serde_json::to_vec_pretty(&json!({"role":role,"node":node,"token":token}))?,
        )?;
        return private(
            &relay,
            &serde_json::to_vec_pretty(&json!({"node":node,role:digest(&token)}))?,
        );
    }
    let pin = root.join("agent").join(format!("{node}.{role}.peer.json"));
    ensure!(
        ![&path, &relay, &pin]
            .iter()
            .any(|p| p.try_exists().unwrap_or(true)),
        "grant already exists"
    );
    let (secret, peer) = pair()?;
    let token = encode(random::<32>()?);
    let profile =
        json!({"role":role,"node":node,"token":token,"secret":secret,"peer":owner["peer"]});
    let routing = json!({"node":node,role:digest(&token)});
    let public = json!({"node":node,"role":role,"peer":peer});
    fs::create_dir_all(root.join(role))?;
    fs::create_dir_all(root.join("relay"))?;
    fs::create_dir_all(root.join("agent"))?;
    private(&path, &serde_json::to_vec_pretty(&profile)?)?;
    private(&relay, &serde_json::to_vec_pretty(&routing)?)?;
    private(&pin, &serde_json::to_vec_pretty(&public)?)
}

pub(crate) struct Peer {
    pub verify: VerifyingKey<MlDsa65>,
    pub encrypt: EK,
}

impl Peer {
    fn parse(p: &Value) -> Result<Self> {
        let verify = B64.decode(field(p, "verify")?)?;
        let encrypt = B64.decode(field(p, "encrypt")?)?;
        Ok(Self {
            verify: VerifyingKey::decode(&verify.as_slice().try_into()?),
            encrypt: EK::new(&encrypt.as_slice().try_into()?)
                .map_err(|_| anyhow!("invalid peer key"))?,
        })
    }

    pub(crate) fn delegates(dir: &Path, node: &str) -> Result<Vec<(&'static str, Self)>> {
        let mut peers = Vec::new();
        for role in DELEGATES {
            let file = dir.join(format!("{node}.{role}.peer.json"));
            if file.try_exists()? {
                let p = read(&file)?;
                ensure!(p["node"] == node && p["role"] == role, "wrong delegate pin");
                peers.push((role, Self::parse(&p["peer"])?));
            }
        }
        Ok(peers)
    }
}

pub struct Identity {
    pub node: String,
    pub token: String,
    pub sign: SigningKey<MlDsa65>,
    pub decrypt: DK,
    pub verify: VerifyingKey<MlDsa65>,
    pub encrypt: EK,
}
impl Identity {
    pub fn load(path: &Path, role: &str) -> Result<Self> {
        let p = read(path)?;
        ensure!(
            p["role"] == role && valid(field(&p, "node")?),
            "wrong profile"
        );
        let bytes = |k: &str| -> Result<Vec<u8>> { Ok(B64.decode(field(&p["secret"], k)?)?) };
        let peer = Peer::parse(&p["peer"])?;
        Ok(Self {
            node: field(&p, "node")?.into(),
            token: field(&p, "token")?.into(),
            sign: SigningKey::from_seed(&bytes("sign")?.as_slice().try_into()?),
            decrypt: DK::from_seed(bytes("kem")?.as_slice().try_into()?),
            verify: peer.verify,
            encrypt: peer.encrypt,
        })
    }
}
