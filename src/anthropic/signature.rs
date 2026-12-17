//! 思考块签名。优先透传原生签名，未签名块使用带独立命名空间的网关签名。
//! 进程内密钥与任何账号无关，兼容签名不能作为上游证明或参与历史回放。
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

const LOCAL_PREFIX: &str = "new-kiro:gateway:v1:";
pub(super) const LEGACY_PLACEHOLDER: &str = "kiro-rs-thinking-signature";
static KEY: LazyLock<Uuid> = LazyLock::new(Uuid::new_v4);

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
    pub fn has_text(&self) -> bool {
        self.local.is_some()
    }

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

    pub fn finish(mut self, model: &str) -> String {
        if !self.native.trim().is_empty() {
            return self.native;
        }
        self.update(model, "");
        let tag = self.local.unwrap().finalize().into_bytes();
        format!("{LOCAL_PREFIX}{}", URL_SAFE_NO_PAD.encode(tag))
    }
}

pub(super) fn for_text(model: &str, text: &str) -> String {
    let mut signature = BlockSignature::default();
    signature.update(model, text);
    signature.finish(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_signature_binds_model_and_text_independent_of_chunking() {
        let mut split = BlockSignature::default();
        split.update("a", "你");
        split.update("a", "好");
        let local = split.finish("a");
        assert!(is_local(&local));
        assert_eq!(local, for_text("a", "你好"));
        assert_ne!(local, for_text("a", "你"));
        assert_ne!(local, for_text("b", "你好"));
    }
}
