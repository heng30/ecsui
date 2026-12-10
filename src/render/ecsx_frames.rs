//! Allocation-free MIRX frame playback over caller-owned storage.

use super::texture::{EcsxLoadError, EcsxTextureOptions, Texture, TextureMeta, map_ecsx_format};
use ecsx::frames::{
    FrameDecodeError, FramePosition, FrameSession, FrameTimeline, FramesError, FramesPlaybackPlan,
    FramesView, PlaybackStorage,
};

/// Failure while opening, planning, or presenting a MIRX frame sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EcsxFramesError {
    Read(ecsx::reader::ReadError),
    Frames(FramesError),
    Playback(FrameDecodeError),
    UnsupportedFormat(ecsx::image::ColorFormat),
    UnsupportedLayout(ecsx::image::SampleLayout),
    NoFramesChunk,
    DimensionOverflow,
}

impl From<ecsx::reader::ReadError> for EcsxFramesError {
    fn from(error: ecsx::reader::ReadError) -> Self {
        Self::Read(error)
    }
}

impl From<FramesError> for EcsxFramesError {
    fn from(error: FramesError) -> Self {
        Self::Frames(error)
    }
}

impl From<FrameDecodeError> for EcsxFramesError {
    fn from(error: FrameDecodeError) -> Self {
        Self::Playback(error)
    }
}

impl From<EcsxLoadError> for EcsxFramesError {
    fn from(error: EcsxLoadError) -> Self {
        match error {
            EcsxLoadError::UnsupportedFormat(format) => Self::UnsupportedFormat(format),
            EcsxLoadError::UnsupportedLayout(layout) => Self::UnsupportedLayout(layout),
            EcsxLoadError::DimensionOverflow => Self::DimensionOverflow,
            _ => unreachable!("surface conversion only returns render-layout errors"),
        }
    }
}

/// Preflighted MIRX frame sequence with exact reusable storage requirements.
#[derive(Clone, Copy, Debug)]
pub struct EcsxFramesPlan<'source> {
    inner: FramesPlaybackPlan<'source>,
    meta: TextureMeta,
}

/// Caller-owned storage retained by a MIRX frame playback session.
pub struct EcsxFramesStorage<'source, 'storage> {
    pub groups: &'storage mut [Option<ecsx::image::UnitGroup<'source>>],
    pub canvas: &'storage mut [u8],
    pub workspace: &'storage mut [u8],
    pub backup: &'storage mut [u8],
}

impl<'source> EcsxFramesPlan<'source> {
    /// Opens the primary FRAMES chunk and validates every frame representation.
    ///
    /// Planning uses caller-owned group slots temporarily. The same storage may
    /// be reused when binding the playback session.
    pub fn open(
        bytes: &'source [u8],
        options: EcsxTextureOptions,
        group_slots: &mut [Option<ecsx::image::UnitGroup<'source>>],
    ) -> Result<Self, EcsxFramesError> {
        let reader = ecsx::Reader::open(bytes)?;
        let primary = reader.primary()?.ok_or(EcsxFramesError::NoFramesChunk)?;
        let frames = primary
            .frames(&options.limits())?
            .ok_or(EcsxFramesError::NoFramesChunk)?;
        Self::from_frames_view(frames, options, group_slots)
    }

    /// Preflights a FRAMES view using caller-owned group slots.
    pub fn from_frames_view(
        frames: FramesView<'source>,
        options: EcsxTextureOptions,
        group_slots: &mut [Option<ecsx::image::UnitGroup<'source>>],
    ) -> Result<Self, EcsxFramesError> {
        let meta = Self::texture_meta(frames)?;
        let inner =
            frames.playback_plan_for(options.decode_request(), options.limits(), group_slots)?;
        Ok(Self { inner, meta })
    }

    /// Validates the sequence's render layout and returns its texture metadata.
    fn texture_meta(frames: FramesView<'_>) -> Result<TextureMeta, EcsxFramesError> {
        let surface = frames.surface();

        if surface.plane_count() != 1 {
            return Err(EcsxFramesError::UnsupportedLayout(surface.sample_layout()));
        }
        let source_format = surface
            .sample_layout()
            .color_format()
            .ok_or(EcsxFramesError::UnsupportedLayout(surface.sample_layout()))?;
        let format = map_ecsx_format(source_format)?;
        Ok(TextureMeta {
            width: surface
                .width()
                .try_into()
                .map_err(|_| EcsxFramesError::DimensionOverflow)?,
            height: surface
                .height()
                .try_into()
                .map_err(|_| EcsxFramesError::DimensionOverflow)?,
            format,
        })
    }

    /// Retains the encoded payload and the validated playback requirements.
    pub fn to_owned_playback(self) -> ecsx::frames::OwnedFramesPlaybackPlan {
        self.inner.to_owned()
    }

    pub const fn meta(self) -> TextureMeta {
        self.meta
    }

    pub const fn frame_count(self) -> u32 {
        self.inner.frames().sequence().frame_count()
    }

    pub const fn timescale_hz(self) -> u32 {
        self.inner.frames().sequence().timescale_hz()
    }

    pub const fn play_count(self) -> u32 {
        self.inner.frames().sequence().play_count()
    }

    pub fn duration_ticks(self, frame: u32) -> Option<u32> {
        self.inner
            .frames()
            .frame(frame)
            .map(|presentation| presentation.duration_ticks())
    }

    pub const fn timeline(self) -> FrameTimeline<'source> {
        self.inner.frames().timeline()
    }

    pub fn frame_at_ticks(self, elapsed_ticks: u64) -> Option<FramePosition> {
        self.timeline().locate(elapsed_ticks)
    }

    pub const fn group_workspace_len(self) -> usize {
        self.inner.group_workspace_len()
    }

    pub const fn canvas_requirements(self) -> ecsx::image::BufferRequirements {
        self.inner.canvas_requirements()
    }

    pub const fn workspace_requirements(self) -> ecsx::image::BufferRequirements {
        self.inner.workspace_requirements()
    }

    pub const fn backup_requirements(self) -> ecsx::image::BufferRequirements {
        self.inner.backup_requirements()
    }

    pub const fn decode_request(self) -> ecsx::image::DecodeRequest {
        self.inner.request()
    }

    pub const fn input_sync(self) -> ecsx::image::CacheSync {
        self.inner.input_sync()
    }

    pub const fn output_sync(self) -> ecsx::image::CacheSync {
        self.inner.output_sync()
    }

    pub const fn input_alignment(self) -> ecsx::types::ByteAlignment {
        self.inner.input_alignment()
    }

    pub const fn input_addresses_are_aligned(self) -> bool {
        self.inner.input_addresses_are_aligned()
    }

    /// Binds reusable playback storage without reading encoded DATA again.
    pub fn bind<'storage>(
        self,
        storage: EcsxFramesStorage<'source, 'storage>,
    ) -> Result<EcsxFramesSession<'source, 'storage>, EcsxFramesError> {
        let EcsxFramesStorage {
            groups,
            canvas,
            workspace,
            backup,
        } = storage;
        let timeline = self.timeline();
        Ok(EcsxFramesSession {
            inner: self.inner.bind(PlaybackStorage {
                groups,
                canvas,
                workspace,
                backup,
            })?,
            timeline,
        })
    }
}

/// Stateful MIRX frame decoder borrowing all mutable playback storage.
pub struct EcsxFramesSession<'source, 'storage> {
    inner: FrameSession<'source, 'storage>,
    timeline: FrameTimeline<'source>,
}

impl EcsxFramesSession<'_, '_> {
    pub const fn current_frame(&self) -> Option<u32> {
        self.inner.current_frame()
    }

    pub const fn decode_request(&self) -> ecsx::image::DecodeRequest {
        self.inner.request()
    }

    pub const fn input_sync(&self) -> ecsx::image::CacheSync {
        self.inner.input_sync()
    }

    pub const fn output_sync(&self) -> ecsx::image::CacheSync {
        self.inner.output_sync()
    }

    /// Saves the decoder position for the same canvas and backup.
    pub const fn cursor(&self) -> ecsx::frames::FrameCursor {
        self.inner.cursor()
    }

    pub fn reset(&mut self) {
        self.inner.reset();
    }

    /// Presents one frame as a borrowed render texture.
    pub fn present(&mut self, frame: u32) -> Result<Texture<'_>, EcsxFramesError> {
        let surface = self.inner.present(frame)?;
        super::texture::texture_from_surface(surface).map_err(Into::into)
    }

    /// Resolves an absolute sequence tick and presents its frame.
    ///
    /// `Ok(None)` means a finite play count has completed.
    pub fn present_at(
        &mut self,
        elapsed_ticks: u64,
    ) -> Result<Option<(FramePosition, Texture<'_>)>, EcsxFramesError> {
        let Some(position) = self.timeline.locate(elapsed_ticks) else {
            return Ok(None);
        };
        let texture = self.present(position.frame())?;
        Ok(Some((position, texture)))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/render/ecsx_frames.rs"]
mod tests;
