use alloc::vec::Vec;

use crate::render::scene::SceneOp;

pub use ecsx::scene::CodecError;

pub fn encode_scene(ops: &[SceneOp]) -> Result<Vec<u8>, CodecError> {
    let ecsx_ops: alloc::vec::Vec<ecsx::scene::SceneOp> =
        ops.iter().cloned().map(Into::into).collect();
    ecsx::scene::Scene::from_ops(ecsx_ops).encode()
}

pub fn decode_scene(payload: &[u8]) -> Result<Vec<SceneOp>, CodecError> {
    let scene = ecsx::scene::Scene::decode(payload)?;
    Ok(scene.ops.into_iter().map(Into::into).collect())
}

#[cfg(test)]
#[path = "../../../tests/unit/render/scene/codec.rs"]
mod tests;
