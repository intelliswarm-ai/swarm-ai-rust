//! Policy-rooted event chains with detached Ed25519 attestations.
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    digest,
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub fn sha256(data: &[u8]) -> String {
    digest::digest(&digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct EvidenceLedger {
    root: String,
    lines: Vec<String>,
}
impl EvidenceLedger {
    pub fn new(policy: &[u8]) -> Self {
        Self {
            root: sha256(policy),
            lines: vec![],
        }
    }
    pub fn record(&mut self, kind: &str, actor: &str, detail: Value) {
        let entry=json!({"seq":self.lines.len(),"type":kind,"actor":actor,"detail":detail,"prevHash":self.root}).to_string();
        self.root = sha256(entry.as_bytes());
        self.lines.push(entry);
    }
    pub fn json_lines(&self) -> String {
        self.lines.join("\n")
    }
    pub fn attest(&self, signer: &EvidenceSigner) -> Attestation {
        Attestation {
            entries: self.lines.len(),
            root: self.root.clone(),
            public_key: signer.public_key(),
            signature: STANDARD.encode(signer.0.sign(self.root.as_bytes())),
        }
    }
}

pub struct EvidenceSigner(Ed25519KeyPair);
impl EvidenceSigner {
    pub fn generate() -> Result<Self, String> {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| "key generation failed")?;
        Self::from_pkcs8(key.as_ref())
    }
    pub fn from_pkcs8(bytes: &[u8]) -> Result<Self, String> {
        Ed25519KeyPair::from_pkcs8(bytes)
            .map(Self)
            .map_err(|e| e.to_string())
    }
    pub fn public_key(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }
}
#[derive(Serialize, Deserialize)]
pub struct Attestation {
    pub entries: usize,
    pub root: String,
    pub public_key: String,
    pub signature: String,
}
impl Attestation {
    /// Verify using a public key obtained independently of the ledger.
    pub fn verify(
        &self,
        policy: &[u8],
        ledger: &str,
        trusted_key: &str,
    ) -> Result<Vec<Value>, String> {
        if self.public_key != trusted_key {
            return Err("unexpected signing key".into());
        }
        let mut previous = sha256(policy);
        let mut events = Vec::new();
        for (seq, line) in ledger.lines().enumerate() {
            let event: Value =
                serde_json::from_str(line).map_err(|e| format!("entry {seq}: {e}"))?;
            if event["seq"].as_u64() != Some(seq as u64)
                || event["prevHash"].as_str() != Some(&previous)
            {
                return Err(format!("chain break at entry {seq}"));
            }
            events.push(event);
            previous = sha256(line.as_bytes());
        }
        if events.len() != self.entries || self.root != previous {
            return Err("ledger length or root mismatch".into());
        }
        let key = STANDARD.decode(trusted_key).map_err(|e| e.to_string())?;
        let signature = STANDARD
            .decode(&self.signature)
            .map_err(|e| e.to_string())?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(previous.as_bytes(), &signature)
            .map_err(|_| "invalid signature")?;
        Ok(events)
    }
}
