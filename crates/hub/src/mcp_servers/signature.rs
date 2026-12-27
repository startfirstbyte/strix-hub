use super::Server;
use anyhow::Result;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

impl Server {
    pub(super) fn review_digest(&self) -> Result<String> {
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(self)?)))
    }

    fn signature(&self, key: &str) -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::new_from_slice(key.as_bytes())?;
        mac.update(&serde_json::to_vec(self)?);
        Ok(mac)
    }
    pub(super) fn trusted(&self, key: &str) -> Result<bool> {
        Ok(self.signature(key)?.verify_slice(&self.mac).is_ok())
    }
    pub(super) fn sign(&mut self, key: &str) -> Result<()> {
        self.mac = self.signature(key)?.finalize().into_bytes().to_vec();
        Ok(())
    }
}
