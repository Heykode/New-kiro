//! 思考块签名。默认透传原生签名，未签名块使用带独立命名空间的网关签名。
//! v1 仅用于展示；v2 封装原生签名。两者都不能直接作为上游签名回放。
use std::sync::{
    LazyLock,
    atomic::{AtomicU64, Ordering},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use sha2::Sha256;
use uuid::Uuid;

const LOCAL_PREFIX: &str = "new-kiro:gateway:v1:";
const WRAPPED_PREFIX: &str = "new-kiro:gateway:v2:";
pub(super) const LEGACY_PLACEHOLDER: &str = "kiro-rs-thinking-signature";
static KEY: LazyLock<Uuid> = LazyLock::new(Uuid::new_v4);

// 与 v1 分开用密钥。每个进程独立生成，计数器只在该密钥下使用，不落盘。
static WRAP_KEY: LazyLock<Option<aead::LessSafeKey>> = LazyLock::new(|| {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).ok()?;
    let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &bytes).ok()?;
    Some(aead::LessSafeKey::new(key))
});
static NEXT_NONCE: AtomicU64 = AtomicU64::new(0);

/// 仅在普通 Messages 转换时建立。校验范围取自鉴权结果与实际路由，不信任回传块内的标记。
#[derive(Debug)]
pub(super) struct GatewayScope {
    model: String,
    context: Vec<u8>,
}

impl GatewayScope {
    pub fn new(
        key: &super::middleware::KeyContext,
        conversation_id: &str,
        model: &str,
        route: &str,
    ) -> Self {
        let context = serde_json::to_vec(&(
            WRAPPED_PREFIX,
            key.key_source.as_str(),
            key.key_id,
            &key.group,
            conversation_id,
            route,
        ))
        .expect("signature context contains only strings and a key id");
        Self {
            model: model.to_owned(),
            context,
        }
    }

    fn aad(&self, block_tag: &[u8]) -> aead::Aad<Vec<u8>> {
        aead::Aad::from([self.context.as_slice(), block_tag].concat())
    }

    fn wrap(&self, native: &str, block_tag: &[u8]) -> Option<String> {
        let key = WRAP_KEY.as_ref()?;
        let counter = NEXT_NONCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        let mut nonce = [0; aead::NONCE_LEN];
        nonce[4..].copy_from_slice(&counter.to_be_bytes());
        let mut data = nonce.to_vec();
        data.extend_from_slice(native.as_bytes());
        let tag = key
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                self.aad(block_tag),
                &mut data[aead::NONCE_LEN..],
            )
            .ok()?;
        data.extend_from_slice(tag.as_ref());
        Some(format!("{WRAPPED_PREFIX}{}", URL_SAFE_NO_PAD.encode(data)))
    }

    pub fn restore(&self, signature: &str, text: &str) -> Option<String> {
        let encoded = signature.strip_prefix(WRAPPED_PREFIX)?;
        let mut data = URL_SAFE_NO_PAD.decode(encoded).ok()?;
        let (nonce, ciphertext) = data.split_at_mut_checked(aead::NONCE_LEN)?;
        let mut block = BlockSignature::default();
        block.update(&self.model, text);
        let tag = block.local?.finalize().into_bytes();
        let bytes = WRAP_KEY
            .as_ref()?
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
                self.aad(&tag),
                ciphertext,
            )
            .ok()?;
        let native = std::str::from_utf8(bytes).ok()?;
        (!native.trim().is_empty() && !is_local(native)).then(|| native.to_owned())
    }
}

pub(super) fn is_local(value: &str) -> bool {
    let value = value.trim();
    value == LEGACY_PLACEHOLDER || value.starts_with("new-kiro:gateway:")
}

#[derive(Default)]
pub(super) struct BlockSignature {
    native: String,
    local: Option<Hmac<Sha256>>,
}

impl BlockSignature {
    pub fn append(&mut self, fragment: &str) {
        self.native.push_str(fragment);
    }

    // 增量处理，流式请求无需保留思考全文。
    pub fn update(&mut self, model: &str, text: &str) {
        let mac = self.local.get_or_insert_with(|| {
            let mut mac = Hmac::<Sha256>::new_from_slice(KEY.as_bytes()).expect("HMAC key");
            mac.update(LOCAL_PREFIX.as_bytes());
            mac.update(model.as_bytes());
            mac.update(&[0]);
            mac
        });
        mac.update(text.as_bytes());
    }

    pub fn finish(mut self, model: &str, gateway: Option<&GatewayScope>) -> String {
        if gateway.is_none() && !self.native.trim().is_empty() {
            return self.native;
        }
        self.update(model, "");
        let tag = self.local.unwrap().finalize().into_bytes();
        if let Some(scope) = gateway
            && !self.native.trim().is_empty()
            && !is_local(&self.native)
        {
            // 封装失败时优先保留可用的原生签名。
            return scope.wrap(&self.native, &tag).unwrap_or(self.native);
        }
        format!("{LOCAL_PREFIX}{}", URL_SAFE_NO_PAD.encode(tag))
    }
}

pub(super) fn for_text(model: &str, text: &str) -> String {
    let mut signature = BlockSignature::default();
    signature.update(model, text);
    signature.finish(model, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_signature_binds_model_and_text_independent_of_chunking() {
        let mut split = BlockSignature::default();
        split.update("a", "你");
        split.update("a", "好");
        let local = split.finish("a", None);
        assert!(is_local(&local));
        assert_eq!(local, for_text("a", "你好"));
        assert_ne!(local, for_text("a", "你"));
        assert_ne!(local, for_text("b", "你好"));
    }

    #[test]
    fn wrapped_signature_rejects_modified_data_and_changed_route_or_principal() {
        use crate::admin::trace_db::TraceKeySource;
        use crate::anthropic::middleware::KeyContext;
        let mut caller = KeyContext {
            key_id: 2,
            group: Some("team".into()),
            key_source: TraceKeySource::ClientKey,
            client_ip: None,
        };
        let scope = GatewayScope::new(&caller, "session", "alias", "target");
        let mut block = BlockSignature::default();
        block.append(" first");
        block.update("alias", "text");
        block.append(" tail\n");
        let token = block.finish("alias", Some(&scope));
        assert_eq!(
            scope.restore(&token, "text").as_deref(),
            Some(" first tail\n")
        );
        let mut bytes = URL_SAFE_NO_PAD
            .decode(token.strip_prefix(WRAPPED_PREFIX).unwrap())
            .unwrap();
        bytes[aead::NONCE_LEN] ^= 1;
        let corrupt = format!("{WRAPPED_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
        assert!(scope.restore(&corrupt, "text").is_none());
        let changed_route = GatewayScope::new(&caller, "session", "alias", "other");
        assert!(changed_route.restore(&token, "text").is_none());
        caller.group = None;
        let changed_group = GatewayScope::new(&caller, "session", "alias", "target");
        assert!(changed_group.restore(&token, "text").is_none());
        caller.group = Some("team".into());
        caller.key_source = TraceKeySource::MasterApiKey;
        let changed_source = GatewayScope::new(&caller, "session", "alias", "target");
        assert!(changed_source.restore(&token, "text").is_none());
    }

    #[test]
    fn gateway_does_not_make_unsigned_or_local_blocks_replayable() {
        let key = crate::anthropic::middleware::KeyContext {
            key_id: 0,
            group: None,
            key_source: crate::admin::trace_db::TraceKeySource::MasterApiKey,
            client_ip: None,
        };
        let scope = GatewayScope::new(&key, "session", "model", "model");
        let local = for_text("model", "test");
        for value in [
            "",
            LEGACY_PLACEHOLDER,
            &local,
            "new-kiro:gateway:v2:invalid",
        ] {
            let mut block = BlockSignature::default();
            block.update("model", "test");
            block.append(value);
            let token = block.finish("model", Some(&scope));
            assert_eq!(token, local);
            assert!(scope.restore(&token, "test").is_none());
        }
    }
}
