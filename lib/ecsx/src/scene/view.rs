use crate::PayloadLimits;

use super::{Scene, VectorReadError};

/// 面向编码后 `VECTOR` 分块负载的零拷贝、已通过预检的借用视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VectorView<'a> {
    payload: &'a [u8],
}

impl<'a> VectorView<'a> {
    /// 校验 `VECTOR` 分块头部、CRC32 与受限语法，不分配任何拥有所有权的 [`Scene`]。
    pub fn open(payload: &'a [u8], limits: &PayloadLimits) -> Result<Self, VectorReadError> {
        Scene::preflight(payload, limits)?;
        Ok(Self { payload })
    }

    /// 返回校验后的原始 `VECTOR` 分块负载字节。
    pub const fn payload(self) -> &'a [u8] {
        self.payload
    }

    /// 在 `limits` 限制内把该负载解码成拥有所有权的 [`Scene`]。
    pub fn decode(self, limits: &PayloadLimits) -> Result<Scene, VectorReadError> {
        Scene::decode_with_limits(self.payload, limits)
    }
}
