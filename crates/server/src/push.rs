use crate::store::{Store, StoredPushSubscription};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::Utc;
use hkdf::Hkdf;
use p256::ecdh::diffie_hellman;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use serde::Serialize;
use sha2::Sha256;
use thiserror::Error;
use tracing::{debug, warn};
use voxloop_core::{OpenUrlEvent, VoiceMessage, extract_http_host};

const KV_VAPID_PRIVATE_KEY: &str = "vapid_private_key";

#[derive(Debug, Error)]
pub enum PushError {
    #[error("store error: {0}")]
    Store(#[from] crate::store::StoreError),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("invalid subscription: {0}")]
    InvalidSubscription(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
}

#[derive(Clone)]
pub struct WebPushManager {
    secret_key: SecretKey,
    public_key_b64: String,
    subject: String,
    http: reqwest::Client,
}

#[derive(Debug, Serialize)]
struct PushPayload<'a> {
    id: &'a str,
    agent_peer: &'a str,
    project: &'a str,
    spoken_text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_url: Option<&'a str>,
    choices: &'a [String],
}

#[derive(Debug, Serialize)]
struct OpenUrlPushPayload<'a> {
    id: &'a str,
    title: &'a str,
    body: &'a str,
    #[serde(rename = "openUrl")]
    open_url: &'a str,
    tag: &'a str,
}

impl WebPushManager {
    pub fn load_or_generate(store: &Store, subject: String) -> Result<Self, PushError> {
        let secret_key = match store.get_kv(KV_VAPID_PRIVATE_KEY)? {
            Some(encoded) => {
                let bytes = decode_b64_flexible(&encoded)
                    .map_err(|e| PushError::Crypto(format!("invalid stored VAPID key: {e}")))?;
                SecretKey::from_slice(&bytes)
                    .map_err(|e| PushError::Crypto(format!("invalid stored P-256 scalar: {e}")))?
            }
            None => {
                let sk = generate_p256_secret()?;
                let encoded = URL_SAFE_NO_PAD.encode(sk.to_bytes());
                store.set_kv(KV_VAPID_PRIVATE_KEY, &encoded)?;
                sk
            }
        };

        let public_uncompressed = secret_key.public_key().to_encoded_point(false);
        let public_key_b64 = URL_SAFE_NO_PAD.encode(public_uncompressed.as_bytes());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;

        Ok(Self {
            secret_key,
            public_key_b64,
            subject,
            http,
        })
    }

    pub fn public_key_b64(&self) -> &str {
        &self.public_key_b64
    }

    pub async fn notify_message(&self, store: &Store, msg: &VoiceMessage) {
        let subs = match store.list_push_subscriptions() {
            Ok(s) => s,
            Err(err) => {
                warn!(error = %err, "failed to load push subscriptions");
                return;
            }
        };
        if subs.is_empty() {
            return;
        }

        let payload = PushPayload {
            id: &msg.id,
            agent_peer: &msg.agent_peer,
            project: &msg.project,
            spoken_text: &msg.spoken_text,
            audio_url: msg.audio_url.as_deref(),
            choices: &msg.choices,
        };
        let payload_bytes = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(err) => {
                warn!(error = %err, "failed to serialize push payload");
                return;
            }
        };

        for sub in subs {
            match self.send_one(&sub, &payload_bytes).await {
                Ok(PushDelivery::Delivered) => {
                    debug!(endpoint = %sub.endpoint, device = %sub.device_id, "web push delivered");
                }
                Ok(PushDelivery::Expired) => {
                    warn!(endpoint = %sub.endpoint, device = %sub.device_id, "removing expired push subscription");
                    let _ = store.delete_push_subscription(&sub.endpoint);
                }
                Err(err) => {
                    warn!(endpoint = %sub.endpoint, device = %sub.device_id, error = %err, "web push failed");
                }
            }
        }
    }

    pub async fn notify_open_url(&self, store: &Store, event: &OpenUrlEvent) -> usize {
        let subs = match store.list_push_subscriptions() {
            Ok(s) => s,
            Err(err) => {
                warn!(error = %err, "failed to load push subscriptions for open_url");
                return 0;
            }
        };
        let matching: Vec<StoredPushSubscription> = subs
            .into_iter()
            .filter(|sub| sub.device_id.trim() == event.target_device)
            .collect();
        if matching.is_empty() {
            return 0;
        }

        let fallback_body = extract_http_host(&event.url).unwrap_or_else(|| event.url.clone());
        let body = event
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&fallback_body);
        let tag = format!("voxloop-open-{}", event.id);
        let payload = OpenUrlPushPayload {
            id: &event.id,
            title: "Open link in browser",
            body,
            open_url: &event.url,
            tag: &tag,
        };
        let payload_bytes = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(err) => {
                warn!(error = %err, "failed to serialize open_url push payload");
                return 0;
            }
        };

        let mut delivered = 0usize;
        for sub in matching {
            match self.send_one(&sub, &payload_bytes).await {
                Ok(PushDelivery::Delivered) => {
                    delivered += 1;
                    debug!(endpoint = %sub.endpoint, device = %sub.device_id, "open_url web push delivered");
                }
                Ok(PushDelivery::Expired) => {
                    warn!(endpoint = %sub.endpoint, device = %sub.device_id, "removing expired push subscription");
                    let _ = store.delete_push_subscription(&sub.endpoint);
                }
                Err(err) => {
                    warn!(endpoint = %sub.endpoint, device = %sub.device_id, error = %err, "open_url web push failed");
                }
            }
        }
        delivered
    }

    async fn send_one(
        &self,
        sub: &StoredPushSubscription,
        payload: &[u8],
    ) -> Result<PushDelivery, PushError> {
        let audience = extract_origin(&sub.endpoint)
            .ok_or_else(|| PushError::InvalidSubscription(format!("bad endpoint URL: {}", sub.endpoint)))?;
        let auth_header = self.build_vapid_authorization(&audience)?;
        let body = encrypt_aes128gcm(payload, &sub.p256dh, &sub.auth_secret)?;

        let resp = self
            .http
            .post(&sub.endpoint)
            .header("Authorization", auth_header)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Encoding", "aes128gcm")
            .header("TTL", "300")
            .header("Urgency", "high")
            .body(body)
            .send()
            .await?;

        let status = resp.status().as_u16();
        if status == 404 || status == 410 {
            return Ok(PushDelivery::Expired);
        }
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(PushError::Crypto(format!(
                "push service returned HTTP {status}: {text}"
            )));
        }
        Ok(PushDelivery::Delivered)
    }

    pub fn build_vapid_authorization(&self, audience: &str) -> Result<String, PushError> {
        let header_json = r#"{"typ":"JWT","alg":"ES256"}"#;
        let exp = Utc::now().timestamp() + 12 * 3600;
        let claims_json = serde_json::json!({
            "aud": audience,
            "exp": exp,
            "sub": self.subject,
        })
        .to_string();

        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header_json.as_bytes()),
            URL_SAFE_NO_PAD.encode(claims_json.as_bytes())
        );

        let signing_key = SigningKey::from(&self.secret_key);
        let sig: Signature = signing_key.sign(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());

        Ok(format!(
            "vapid t={signing_input}.{sig_b64}, k={}",
            self.public_key_b64
        ))
    }
}

enum PushDelivery {
    Delivered,
    Expired,
}

/// Encrypts a Web Push payload according to RFC 8291 (`aes128gcm`).
pub fn encrypt_aes128gcm(
    plaintext: &[u8],
    ua_p256dh_b64: &str,
    ua_auth_b64: &str,
) -> Result<Vec<u8>, PushError> {
    let ua_pub_bytes = decode_b64_flexible(ua_p256dh_b64)
        .map_err(|e| PushError::InvalidSubscription(format!("invalid p256dh: {e}")))?;
    let ua_auth = decode_b64_flexible(ua_auth_b64)
        .map_err(|e| PushError::InvalidSubscription(format!("invalid auth_secret: {e}")))?;
    if ua_auth.len() != 16 {
        return Err(PushError::InvalidSubscription(format!(
            "auth_secret must be 16 bytes, got {}",
            ua_auth.len()
        )));
    }

    let ua_public = PublicKey::from_sec1_bytes(&ua_pub_bytes)
        .map_err(|e| PushError::InvalidSubscription(format!("invalid P-256 public key: {e}")))?;
    let ua_pub_uncompressed = ua_public.to_encoded_point(false);

    let as_secret = generate_p256_secret()?;
    let as_pub_uncompressed = as_secret.public_key().to_encoded_point(false);

    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).map_err(|e| PushError::Crypto(e.to_string()))?;

    let shared = diffie_hellman(as_secret.to_nonzero_scalar(), ua_public.as_affine());

    // Step 1: IKM = HKDF-SHA-256(salt = auth_secret, ikm = ecdh_secret, info = "WebPush: info\0" || ua_pub || as_pub, L = 32)
    let hk_ikm = Hkdf::<Sha256>::new(Some(&ua_auth), &shared.raw_secret_bytes()[..]);
    let mut key_info = Vec::with_capacity(14 + 65 + 65);
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(ua_pub_uncompressed.as_bytes());
    key_info.extend_from_slice(as_pub_uncompressed.as_bytes());
    let mut ikm = [0u8; 32];
    hk_ikm
        .expand(&key_info, &mut ikm)
        .map_err(|e| PushError::Crypto(format!("hkdf ikm expand failed: {e}")))?;

    // Step 2: CEK (16 bytes) & Nonce (12 bytes) from salt + IKM
    let hk_cek = Hkdf::<Sha256>::new(Some(&salt), &ikm);
    let mut cek = [0u8; 16];
    hk_cek
        .expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .map_err(|e| PushError::Crypto(format!("hkdf cek expand failed: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    hk_cek
        .expand(b"Content-Encoding: nonce\0", &mut nonce_bytes)
        .map_err(|e| PushError::Crypto(format!("hkdf nonce expand failed: {e}")))?;

    // Step 3: AES-128-GCM encrypt (plaintext || 0x02 final-record delimiter)
    let mut padded = Vec::with_capacity(plaintext.len() + 1);
    padded.extend_from_slice(plaintext);
    padded.push(0x02);

    let cipher = Aes128Gcm::new_from_slice(&cek)
        .map_err(|e| PushError::Crypto(format!("aes-128-gcm init: {e}")))?;
    let nonce: Nonce<_> = nonce_bytes.into();
    let ciphertext = cipher
        .encrypt(&nonce, padded.as_slice())
        .map_err(|e| PushError::Crypto(format!("aes-128-gcm encrypt: {e}")))?;

    // Step 4: RFC 8188 coding header: salt(16) || rs(4) || idlen(1) || keyid(65) || ciphertext
    let rs: u32 = 4096;
    let as_pub_bytes = as_pub_uncompressed.as_bytes();
    let mut out = Vec::with_capacity(16 + 4 + 1 + as_pub_bytes.len() + ciphertext.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&rs.to_be_bytes());
    out.push(as_pub_bytes.len() as u8);
    out.extend_from_slice(as_pub_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn generate_p256_secret() -> Result<SecretKey, PushError> {
    let mut raw = [0u8; 32];
    for _ in 0..16 {
        getrandom::getrandom(&mut raw).map_err(|e| PushError::Crypto(e.to_string()))?;
        if let Ok(sk) = SecretKey::from_slice(&raw) {
            return Ok(sk);
        }
    }
    Err(PushError::Crypto(
        "failed to generate valid P-256 private key".to_string(),
    ))
}

fn decode_b64_flexible(input: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let trimmed = input.trim();
    URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| URL_SAFE.decode(trimmed))
        .or_else(|_| STANDARD.decode(trimmed))
}

fn extract_origin(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    match parsed.port() {
        Some(port) => Some(format!("{}://{host}:{port}", parsed.scheme())),
        None => Some(format!("{}://{host}", parsed.scheme())),
    }
}
