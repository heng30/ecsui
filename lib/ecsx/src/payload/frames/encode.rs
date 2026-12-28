use alloc::vec::Vec;

use super::{
    FrameCandidate, FrameChoice, FramePolicy, FrameSelectionError, FrameSelector, FrameSequence,
    FrameStorage, FrameTimingError, FramesAsset, FramesEncodeError,
};
use crate::{
    ByteAlignment,
    coding::{
        CodingId, FrameDelta, FrameDeltaError, Frequency, FrequencyError, FrequencyGeometry, Lz4,
        Lz4Error, Pixel, PixelError, Rle, RleError,
    },
    image::{
        GroupSelection, ReferenceMode, Region, RegionError, SurfaceDescriptor, TileGrid,
        TileGridError, UNIT_GROUP_RECORD_LEN, UnitGroupRecord,
    },
    media::{
        CODING_RECORD_LEN, CodingRecord, UnitIndexEncoding, UnitIndexError, UnitSelectionEncoding,
        UnitSelectionError,
    },
};

/// [`FramesEncoder`] 考虑的无损编码配置集合。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameEncodingSet {
    raw: bool,
    rle: bool,
    pixel: bool,
    lz4: bool,
    frequency_reversible: bool,
    frequency_quality: Option<u8>,
    delta: bool,
}

impl FrameEncodingSet {
    /// 启用所有无损整帧编码配置。
    pub const fn lossless() -> Self {
        Self {
            raw: true,
            rle: true,
            pixel: true,
            lz4: true,
            frequency_reversible: true,
            frequency_quality: None,
            delta: true,
        }
    }

    /// 设置是否启用原始（未压缩）整帧候选。
    pub const fn with_raw(mut self, enabled: bool) -> Self {
        self.raw = enabled;
        self
    }

    /// 设置是否启用 RLE 编码候选。
    pub const fn with_rle(mut self, enabled: bool) -> Self {
        self.rle = enabled;
        self
    }

    /// 设置是否启用像素编码候选。
    pub const fn with_pixel(mut self, enabled: bool) -> Self {
        self.pixel = enabled;
        self
    }

    /// 设置是否启用 LZ4 编码候选。
    pub const fn with_lz4(mut self, enabled: bool) -> Self {
        self.lz4 = enabled;
        self
    }

    /// 设置是否启用可逆频域编码候选。
    pub const fn with_reversible_frequency(mut self, enabled: bool) -> Self {
        self.frequency_reversible = enabled;
        self
    }

    /// 启用指定质量的量化频域编码候选。
    ///
    /// # 错误
    /// `quality` 不被 [`Frequency::quantized`] 接受时返回错误。
    pub fn with_quantized_frequency(mut self, quality: u8) -> Result<Self, FrequencyError> {
        Frequency::quantized(quality)?;
        self.frequency_quality = Some(quality);
        Ok(self)
    }

    /// 关闭量化频域编码候选。
    pub const fn without_quantized_frequency(mut self) -> Self {
        self.frequency_quality = None;
        self
    }

    /// 设置是否启用帧间差分编码候选。
    pub const fn with_delta(mut self, enabled: bool) -> Self {
        self.delta = enabled;
        self
    }
}

impl Default for FrameEncodingSet {
    /// 返回启用全部无损整帧配置的默认集合。
    fn default() -> Self {
        Self::lossless()
    }
}

/// 为单个已存储帧组选定的编码方式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameEncoding {
    Raw,
    Rle,
    Pixel,
    Lz4,
    FrequencyReversible,
    FrequencyQuantized(u8),
    Delta,
}

impl FrameEncoding {
    /// 返回该编码方式对应的 `CodingId` 标识。
    pub const fn coding_id(self) -> CodingId {
        match self {
            Self::Raw => CodingId::RAW,
            Self::Rle => CodingId::RLE,
            Self::Pixel => CodingId::PIXEL,
            Self::Lz4 => CodingId::LZ4,
            Self::FrequencyReversible => CodingId::FREQUENCY_REVERSIBLE,
            Self::FrequencyQuantized(_) => CodingId::FREQUENCY_QUANTIZED,
            Self::Delta => CodingId::FRAME_DELTA,
        }
    }

    /// 构造描述该编码方式及其参数的编码记录。
    fn record(&self) -> CodingRecord<'_> {
        match self {
            Self::Raw => CodingRecord::RAW,
            Self::Rle => Rle::new().record(),
            Self::Pixel => CodingRecord::new(CodingId::PIXEL, 1, &[]),
            Self::Lz4 => Lz4::new().record(),
            Self::FrequencyReversible => CodingRecord::new(CodingId::FREQUENCY_REVERSIBLE, 1, &[]),
            Self::FrequencyQuantized(quality) => CodingRecord::new(
                CodingId::FREQUENCY_QUANTIZED,
                1,
                core::slice::from_ref(quality),
            ),
            Self::Delta => FrameDelta::new().record(),
        }
    }

    /// 仅量化频域编码为有损，其余均返回 `true`。
    const fn is_lossless(self) -> bool {
        !matches!(self, Self::FrequencyQuantized(_))
    }
}

/// 单帧选定的表示形式及其精确的增量存储开销。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameWriteReport {
    frame: u32,
    storage: FrameStorage,
    encoding: Option<FrameEncoding>,
    encoded_bytes: u32,
    stored_bytes: u64,
    delta_frames: u16,
}

impl FrameWriteReport {
    /// 返回该报告对应的帧号。
    pub const fn frame(self) -> u32 {
        self.frame
    }

    /// 返回该帧选定的存储方式。
    pub const fn storage(self) -> FrameStorage {
        self.storage
    }

    /// 返回该帧选定的编码方式；省略帧返回 `None`。
    pub const fn encoding(self) -> Option<FrameEncoding> {
        self.encoding
    }

    /// 返回编码后负载的字节数。
    pub const fn encoded_bytes(self) -> u32 {
        self.encoded_bytes
    }

    /// 返回该帧在容器中占用的总增量字节数（含对齐填充与记录开销）。
    pub const fn stored_bytes(self) -> u64 {
        self.stored_bytes
    }

    /// 返回该帧距上一个独立帧的差分帧数。
    pub const fn delta_frames(self) -> u16 {
        self.delta_frames
    }
}

/// 完成的规范 `FRAMES` 负载，同时附带确定性的生成决策。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedFrames {
    payload: Vec<u8>,
    reports: Vec<FrameWriteReport>,
}

impl EncodedFrames {
    /// 借出编码后的完整负载字节。
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// 取走编码后的完整负载字节。
    pub fn into_payload(self) -> Vec<u8> {
        self.payload
    }

    /// 返回每帧的写入报告切片。
    pub fn reports(&self) -> &[FrameWriteReport] {
        &self.reports
    }
}

impl AsRef<[u8]> for EncodedFrames {
    /// 以字节切片形式返回负载。
    fn as_ref(&self) -> &[u8] {
        self.payload()
    }
}

#[derive(Debug)]
struct PreparedCandidate {
    candidate: FrameCandidate,
    encoding: Option<FrameEncoding>,
    bytes: Vec<u8>,
    encoded_bytes: usize,
    reconstructed: Option<Vec<u8>>,
    layout: PreparedLayout,
}

#[derive(Debug)]
enum PreparedLayout {
    Whole,
    Sparse {
        tile_width: u32,
        tile_height: u32,
        selection: GroupSelection,
        index_encoding: Option<UnitIndexEncoding>,
        index: Vec<u8>,
    },
}

#[derive(Debug)]
struct ChangedTiles {
    grid: TileGrid,
    cells: Vec<u32>,
    offsets: Vec<u32>,
    current: Vec<u8>,
    previous: Vec<u8>,
}

impl ChangedTiles {
    /// 逐个瓦片对比当前帧与上一帧，收集内容发生变化的瓦片及其紧凑数据。
    ///
    /// # 错误
    /// 表面字节长度不匹配、区域映射失败、分配失败或尺寸溢出时返回错误。
    fn collect(
        surface: SurfaceDescriptor,
        grid: TileGrid,
        current: &[u8],
        previous: &[u8],
    ) -> Result<Self, FrameWriteError> {
        let current_surface = TightSurface::new(surface, current)?;
        let previous_surface = TightSurface::new(surface, previous)?;
        let mut changed = Self {
            grid,
            cells: Vec::new(),
            offsets: alloc::vec![0],
            current: Vec::new(),
            previous: Vec::new(),
        };
        let mut current_tile = Vec::new();
        let mut previous_tile = Vec::new();
        for (cell, region) in grid.iter().enumerate() {
            current_surface.copy_region(region, &mut current_tile)?;
            previous_surface.copy_region(region, &mut previous_tile)?;
            if current_tile != previous_tile {
                changed
                    .cells
                    .try_reserve(1)
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
                changed
                    .offsets
                    .try_reserve(1)
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
                changed
                    .current
                    .try_reserve(current_tile.len())
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
                changed
                    .previous
                    .try_reserve(previous_tile.len())
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
                changed
                    .cells
                    .push(u32::try_from(cell).map_err(|_| FrameWriteError::SizeOverflow)?);
                changed.current.extend_from_slice(&current_tile);
                changed.previous.extend_from_slice(&previous_tile);
                changed.offsets.push(
                    u32::try_from(changed.current.len())
                        .map_err(|_| FrameWriteError::SizeOverflow)?,
                );
            }
        }
        Ok(changed)
    }

    /// 返回发生变化的瓦片数量。
    fn len(&self) -> usize {
        self.cells.len()
    }

    /// 判断是否没有发生变化的瓦片。
    fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// 返回第 `index` 个变化瓦片对应的网格区域。
    ///
    /// # Panic
    /// `index` 越界时取网格单元会 panic。
    fn region(&self, index: usize) -> Region {
        self.grid
            .get(self.cells[index] as usize)
            .expect("collected tile remains in grid")
    }

    /// 返回第 `index` 个变化瓦片在当前帧中的紧凑字节。
    fn current(&self, index: usize) -> &[u8] {
        &self.current[self.range(index)]
    }

    /// 返回第 `index` 个变化瓦片在上一帧中的紧凑字节。
    fn previous(&self, index: usize) -> &[u8] {
        &self.previous[self.range(index)]
    }

    /// 返回第 `index` 个变化瓦片在紧凑数组中的字节范围。
    fn range(&self, index: usize) -> core::ops::Range<usize> {
        self.offsets[index] as usize..self.offsets[index + 1] as usize
    }
}

/// 宿主侧构建器，用于生成规范的分区式 `FRAMES` 负载。
///
/// 输入帧采用表面的紧凑平面顺序。上一次重建帧与 LZ4 工作区会在多次调用间
/// 复用；最终生成的负载仍可供零分配读取器与调用方对齐的回放使用。
#[derive(Debug)]
pub struct FramesEncoder {
    sequence: FrameSequence,
    surface: SurfaceDescriptor,
    profiles: FrameEncodingSet,
    selector: FrameSelector,
    input_alignment: ByteAlignment,
    tile_size: Option<(u32, u32)>,
    sample_bytes: usize,
    previous: Vec<u8>,
    codings: Vec<FrameEncoding>,
    groups: Vec<UnitGroupRecord>,
    frame_group_counts: Vec<u32>,
    durations: Vec<u32>,
    keyframes: Vec<u32>,
    data: Vec<u8>,
    indexes: Vec<u8>,
    color_table: Vec<u8>,
    reports: Vec<FrameWriteReport>,
    candidates: Vec<PreparedCandidate>,
    lz4_table: Vec<u32>,
}

impl FramesEncoder {
    /// 为指定帧序列与表面初始化编码器，并预分配上一帧、LZ4 表与候选存储。
    ///
    /// # 错误
    /// 表面紧凑字节数无法计算或内存分配失败时返回错误。
    pub fn new(
        sequence: FrameSequence,
        surface: SurfaceDescriptor,
    ) -> Result<Self, FrameWriteError> {
        let sample_bytes = tight_sample_bytes(surface)?;
        let mut previous = Vec::new();
        previous
            .try_reserve_exact(sample_bytes)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        let mut lz4_table = Vec::new();
        lz4_table
            .try_reserve_exact(Lz4::TABLE_LEN)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        lz4_table.resize(Lz4::TABLE_LEN, 0);
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(16)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        Ok(Self {
            sequence,
            surface,
            profiles: FrameEncodingSet::default(),
            selector: FrameSelector::new(FramePolicy::new(sequence.max_delta_frames())),
            input_alignment: ByteAlignment::ONE,
            tile_size: Some((32, 32)),
            sample_bytes,
            previous,
            codings: Vec::new(),
            groups: Vec::new(),
            frame_group_counts: Vec::new(),
            durations: Vec::new(),
            keyframes: Vec::new(),
            data: Vec::new(),
            indexes: Vec::new(),
            color_table: Vec::new(),
            reports: Vec::new(),
            candidates,
            lz4_table,
        })
    }

    /// 设置候选编码配置集合。
    ///
    /// # 错误
    /// 已开始写入帧后返回 [`FrameWriteError::AlreadyStarted`]。
    pub fn with_profiles(mut self, profiles: FrameEncodingSet) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        self.profiles = profiles;
        Ok(self)
    }

    /// 设置帧选择策略，要求其最大差分帧数不超过序列上限。
    ///
    /// # 错误
    /// 已开始写入帧或策略上限超过序列上限时返回错误。
    pub fn with_policy(mut self, policy: FramePolicy) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        if policy.max_delta_frames() > self.sequence.max_delta_frames() {
            return Err(FrameWriteError::DeltaPolicyExceedsSequence {
                policy: policy.max_delta_frames(),
                sequence: self.sequence.max_delta_frames(),
            });
        }
        self.selector = FrameSelector::new(policy);
        Ok(self)
    }

    /// 对齐 `DATA` 中每个编码单元的起始位置。
    pub fn with_input_alignment(
        mut self,
        alignment: ByteAlignment,
    ) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        self.input_alignment = alignment;
        Ok(self)
    }

    /// 启用基于共享表面瓦片网格的稀疏帧候选。
    pub fn with_tiles(mut self, width: u32, height: u32) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        self.surface.tile_grid(width, height)?;
        self.tile_size = Some((width, height));
        Ok(self)
    }

    /// 禁用稀疏帧候选，但保留整帧编码配置。
    pub fn without_tiles(mut self) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        self.tile_size = None;
        Ok(self)
    }

    /// 存储索引采样布局所需的精确 RGBA 调色板。
    pub fn with_color_table(mut self, rgba: &[u8]) -> Result<Self, FrameWriteError> {
        self.ensure_not_started()?;
        let expected = self
            .surface
            .sample_layout()
            .color_table_entries()
            .map_or(0, |entries| entries as usize * 4);
        if rgba.len() != expected {
            return Err(FrameWriteError::ColorTableLengthMismatch {
                expected,
                actual: rgba.len(),
            });
        }
        self.color_table.clear();
        self.color_table
            .try_reserve_exact(rgba.len())
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        self.color_table.extend_from_slice(rgba);
        Ok(self)
    }

    /// 返回已写入的帧数量。
    pub const fn frame_count(&self) -> u32 {
        self.selector.frame()
    }

    /// 返回单帧紧凑采样占用的字节数。
    pub const fn sample_bytes(&self) -> usize {
        self.sample_bytes
    }

    /// 返回已提交帧的写入报告切片。
    pub fn reports(&self) -> &[FrameWriteReport] {
        &self.reports
    }

    /// 若尚未写任何帧则返回 `Ok(())`，否则返回 [`FrameWriteError::AlreadyStarted`]。
    fn ensure_not_started(&self) -> Result<(), FrameWriteError> {
        if self.selector.frame() == 0 {
            Ok(())
        } else {
            Err(FrameWriteError::AlreadyStarted)
        }
    }

    /// 原子地选择并存储一帧（使用序列默认时长）。
    pub fn push(&mut self, samples: &[u8]) -> Result<FrameWriteReport, FrameWriteError> {
        self.push_with_duration(samples, self.sequence.default_duration_ticks())
    }

    /// 按给定序列时长（tick）原子地选择并存储一帧。
    pub fn push_with_duration(
        &mut self,
        samples: &[u8],
        duration_ticks: u32,
    ) -> Result<FrameWriteReport, FrameWriteError> {
        if self.selector.frame() >= self.sequence.frame_count() {
            return Err(FrameWriteError::TooManyFrames {
                expected: self.sequence.frame_count(),
            });
        }
        if samples.len() != self.sample_bytes {
            return Err(FrameWriteError::SampleLengthMismatch {
                expected: self.sample_bytes,
                actual: samples.len(),
            });
        }
        if duration_ticks == 0 {
            return Err(FrameWriteError::Timing(FrameTimingError::ZeroDuration {
                frame: self.selector.frame(),
            }));
        }

        self.prepare_candidates(samples)?;
        let mut offered = [FrameCandidate::omitted(); 16];
        for (slot, prepared) in offered.iter_mut().zip(&self.candidates) {
            *slot = prepared.candidate;
        }
        let mut next_selector = self.selector;
        let choice = next_selector.select(&offered[..self.candidates.len()])?;
        let selected = self
            .candidates
            .iter()
            .position(|prepared| prepared.candidate == choice.candidate())
            .expect("selected offered candidate");
        let prepared = self.candidates.swap_remove(selected);
        let report = self.commit(choice, prepared, samples, duration_ticks)?;
        self.selector = next_selector;
        self.candidates.clear();
        Ok(report)
    }

    /// 校验帧数已满后组装并编码 `FRAMES` 负载。
    ///
    /// # 错误
    /// 帧数不符、资源记录构造、时长或关键帧写入及负载编码失败时返回错误。
    pub fn finish(self) -> Result<EncodedFrames, FrameWriteError> {
        if self.selector.frame() != self.sequence.frame_count() {
            return Err(FrameWriteError::FrameCountMismatch {
                expected: self.sequence.frame_count(),
                actual: self.selector.frame(),
            });
        }
        let records: Vec<_> = self.codings.iter().map(FrameEncoding::record).collect();
        let mut asset = FramesAsset::from_records(
            self.sequence,
            self.surface,
            &records,
            &self.groups,
            &self.frame_group_counts,
            &self.indexes,
            &self.data,
        )?;
        if !self.color_table.is_empty() {
            asset = asset.with_color_table(&self.color_table);
        }
        let asset = asset.with_durations(&self.durations)?;
        let asset = asset.with_keyframes(&self.keyframes)?;
        Ok(EncodedFrames {
            payload: asset.encode()?,
            reports: self.reports,
        })
    }

    /// 生成当前帧的整帧与稀疏候选，并估算各自的存储字节数。
    fn prepare_candidates(&mut self, samples: &[u8]) -> Result<(), FrameWriteError> {
        self.candidates.clear();
        if !self.previous.is_empty() && self.previous == samples {
            self.candidates.push(PreparedCandidate {
                candidate: FrameCandidate::omitted(),
                encoding: None,
                bytes: Vec::new(),
                encoded_bytes: 0,
                reconstructed: None,
                layout: PreparedLayout::Whole,
            });
        }
        if self.profiles.raw {
            let mut bytes = allocated(samples.len())?;
            bytes.copy_from_slice(samples);
            self.add_candidate(FrameStorage::Keyframe, FrameEncoding::Raw, bytes, None)?;
        }
        if self.profiles.rle {
            let codec = Rle::new();
            let mut bytes = allocated(codec.encoded_len(samples)?)?;
            let len = codec.encode_into(samples, &mut bytes)?;
            bytes.truncate(len);
            self.add_candidate(FrameStorage::Keyframe, FrameEncoding::Rle, bytes, None)?;
        }
        if self.profiles.pixel
            && matches!(
                self.surface.sample_layout(),
                crate::image::SampleLayout::RGB888 | crate::image::SampleLayout::RGBA8888
            )
        {
            let codec = Pixel::new(self.surface.sample_layout())?;
            let mut bytes = allocated(codec.encoded_len(samples)?)?;
            let len = codec.encode_into(samples, &mut bytes)?;
            bytes.truncate(len);
            self.add_candidate(FrameStorage::Keyframe, FrameEncoding::Pixel, bytes, None)?;
        }
        if self.profiles.lz4 {
            let mut encoder = Lz4::new().encoder(&mut self.lz4_table)?;
            let mut bytes = allocated(encoder.encoded_len(samples)?)?;
            let len = encoder.encode_into(samples, &mut bytes)?;
            bytes.truncate(len);
            self.add_candidate(FrameStorage::Keyframe, FrameEncoding::Lz4, bytes, None)?;
        }
        if self.profiles.frequency_reversible && frequency_supported(self.surface) {
            let (bytes, _) = encode_frequency(Frequency::reversible(), self.surface, samples)?;
            self.add_candidate(
                FrameStorage::Keyframe,
                FrameEncoding::FrequencyReversible,
                bytes,
                None,
            )?;
        }
        if let Some(quality) = self.profiles.frequency_quality
            && frequency_supported(self.surface)
        {
            let codec = Frequency::quantized(quality)?;
            let (bytes, reconstructed) = encode_frequency(codec, self.surface, samples)?;
            self.add_candidate(
                FrameStorage::Keyframe,
                FrameEncoding::FrequencyQuantized(quality),
                bytes,
                reconstructed,
            )?;
        }
        if self.profiles.delta && !self.previous.is_empty() {
            let codec = FrameDelta::new();
            let mut bytes = allocated(codec.encoded_len(&self.previous, samples)?)?;
            let len = codec.encode_into(&self.previous, samples, &mut bytes)?;
            bytes.truncate(len);
            self.add_candidate(FrameStorage::Delta, FrameEncoding::Delta, bytes, None)?;
        }
        if let Some((tile_width, tile_height)) = self.tile_size
            && !self.previous.is_empty()
        {
            let grid = self.surface.tile_grid(tile_width, tile_height)?;
            let changed = ChangedTiles::collect(self.surface, grid, samples, &self.previous)?;
            if !changed.is_empty() {
                self.prepare_sparse_candidates(&changed)?;
            }
        }
        Ok(())
    }

    /// 登记一个整帧候选，并将其对齐填充、负载与记录开销计入存储字节数。
    fn add_candidate(
        &mut self,
        storage: FrameStorage,
        encoding: FrameEncoding,
        bytes: Vec<u8>,
        reconstructed: Option<Vec<u8>>,
    ) -> Result<(), FrameWriteError> {
        let padding = aligned_padding(self.data.len(), self.input_alignment)?;
        let setup = if self.codings.contains(&encoding) {
            0
        } else {
            CODING_RECORD_LEN + encoding.record().params().len()
        };
        let stored = padding
            .checked_add(bytes.len())
            .and_then(|value| value.checked_add(UNIT_GROUP_RECORD_LEN))
            .and_then(|value| value.checked_add(setup))
            .ok_or(FrameWriteError::SizeOverflow)? as u64;
        let mut candidate = match storage {
            FrameStorage::Keyframe => FrameCandidate::keyframe(encoding.coding_id(), stored),
            FrameStorage::Delta => FrameCandidate::delta(stored),
            FrameStorage::Sparse => FrameCandidate::sparse(encoding.coding_id(), stored),
            FrameStorage::Omitted => FrameCandidate::omitted(),
        }
        .with_decode_cost(self.sample_bytes as u64, self.sample_bytes as u64);
        if !encoding.is_lossless() {
            candidate = candidate.lossy();
        }
        self.candidates.push(PreparedCandidate {
            candidate,
            encoding: Some(encoding),
            encoded_bytes: bytes.len(),
            bytes,
            reconstructed,
            layout: PreparedLayout::Whole,
        });
        Ok(())
    }

    /// 针对已变化的瓦片集合生成已启用编码的稀疏候选。
    /// 若变化覆盖整个网格则直接跳过（否则整帧候选已覆盖）。
    fn prepare_sparse_candidates(&mut self, changed: &ChangedTiles) -> Result<(), FrameWriteError> {
        if changed.len() == changed.grid.len() {
            return Ok(());
        }
        if self.profiles.raw {
            self.add_sparse_candidate(changed, FrameEncoding::Raw)?;
        }
        if self.profiles.rle {
            self.add_sparse_candidate(changed, FrameEncoding::Rle)?;
        }
        if self.profiles.pixel
            && matches!(
                self.surface.sample_layout(),
                crate::image::SampleLayout::RGB888 | crate::image::SampleLayout::RGBA8888
            )
        {
            self.add_sparse_candidate(changed, FrameEncoding::Pixel)?;
        }
        if self.profiles.lz4 {
            self.add_sparse_candidate(changed, FrameEncoding::Lz4)?;
        }
        if self.profiles.frequency_reversible
            && changed
                .grid
                .iter()
                .all(|region| frequency_region_supported(self.surface, region))
        {
            self.add_sparse_candidate(changed, FrameEncoding::FrequencyReversible)?;
        }
        if let Some(quality) = self.profiles.frequency_quality
            && changed
                .grid
                .iter()
                .all(|region| frequency_region_supported(self.surface, region))
        {
            self.add_sparse_candidate(changed, FrameEncoding::FrequencyQuantized(quality))?;
        }
        if self.profiles.delta {
            self.add_sparse_candidate(changed, FrameEncoding::Delta)?;
        }
        Ok(())
    }

    /// 编码所有变化瓦片并登记一个稀疏候选，同时构造选择位图与可选长度索引。
    fn add_sparse_candidate(
        &mut self,
        changed: &ChangedTiles,
        encoding: FrameEncoding,
    ) -> Result<(), FrameWriteError> {
        let mut bytes = Vec::new();
        let mut lengths = Vec::new();
        lengths
            .try_reserve_exact(changed.len())
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        let mut encoded_bytes = 0usize;
        let mut decoded_bytes = 0u64;
        let mut workspace_bytes = 0u64;
        let mut reconstructed = if encoding.is_lossless() {
            None
        } else {
            let mut output = allocated(self.previous.len())?;
            output.copy_from_slice(&self.previous);
            Some(output)
        };

        for index in 0..changed.len() {
            let region = changed.region(index);
            let (encoded, decoded) = self.encode_sparse_unit(
                encoding,
                region,
                changed.current(index),
                changed.previous(index),
            )?;
            let padding = aligned_padding(bytes.len(), self.input_alignment)?;
            bytes
                .try_reserve(padding + encoded.len())
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            bytes.resize(bytes.len() + padding, 0);
            bytes.extend_from_slice(&encoded);
            lengths.push(u32::try_from(encoded.len()).map_err(|_| FrameWriteError::SizeOverflow)?);
            encoded_bytes = encoded_bytes
                .checked_add(encoded.len())
                .ok_or(FrameWriteError::SizeOverflow)?;
            decoded_bytes = decoded_bytes
                .checked_add(changed.current(index).len() as u64)
                .ok_or(FrameWriteError::SizeOverflow)?;
            workspace_bytes = workspace_bytes.max(changed.current(index).len() as u64);
            if let (Some(output), Some(decoded)) = (&mut reconstructed, decoded) {
                TightSurface::replace_region(self.surface, output, region, &decoded)?;
            }
        }

        let (selection, mut index) = encode_selection(changed.grid, &changed.cells)?;
        let index_encoding = if lengths.windows(2).all(|pair| pair[0] == pair[1]) {
            None
        } else {
            let encoding = if lengths.iter().all(|&length| length <= u32::from(u16::MAX)) {
                UnitIndexEncoding::Lengths16
            } else {
                UnitIndexEncoding::Lengths32
            };
            let offset = index.len();
            let needed = encoding.encoded_len(&lengths, self.input_alignment)?;
            index
                .try_reserve(needed)
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            index.resize(offset + needed, 0);
            encoding.encode_into(&lengths, self.input_alignment, &mut index[offset..])?;
            Some(encoding)
        };

        let padding = aligned_padding(self.data.len(), self.input_alignment)?;
        let setup = if self.codings.contains(&encoding) {
            0
        } else {
            CODING_RECORD_LEN + encoding.record().params().len()
        };
        let stored = padding
            .checked_add(bytes.len())
            .and_then(|value| value.checked_add(index.len()))
            .and_then(|value| value.checked_add(UNIT_GROUP_RECORD_LEN))
            .and_then(|value| value.checked_add(setup))
            .ok_or(FrameWriteError::SizeOverflow)? as u64;
        let mut candidate = FrameCandidate::sparse(encoding.coding_id(), stored)
            .with_decode_cost(decoded_bytes, workspace_bytes);
        if !encoding.is_lossless() {
            candidate = candidate.lossy();
        }
        self.candidates.push(PreparedCandidate {
            candidate,
            encoding: Some(encoding),
            bytes,
            encoded_bytes,
            reconstructed,
            layout: PreparedLayout::Sparse {
                tile_width: changed.grid.tile_width(),
                tile_height: changed.grid.tile_height(),
                selection,
                index_encoding,
                index,
            },
        });
        Ok(())
    }

    /// 用指定编码压缩单个区域的当前样本，并在有损时返回重建后的样本。
    fn encode_sparse_unit(
        &mut self,
        encoding: FrameEncoding,
        region: Region,
        current: &[u8],
        previous: &[u8],
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), FrameWriteError> {
        match encoding {
            FrameEncoding::Raw => {
                let mut bytes = allocated(current.len())?;
                bytes.copy_from_slice(current);
                Ok((bytes, None))
            }
            FrameEncoding::Rle => {
                let codec = Rle::new();
                let mut bytes = allocated(codec.encoded_len(current)?)?;
                let len = codec.encode_into(current, &mut bytes)?;
                bytes.truncate(len);
                Ok((bytes, None))
            }
            FrameEncoding::Pixel => {
                let codec = Pixel::new(self.surface.sample_layout())?;
                let mut bytes = allocated(codec.encoded_len(current)?)?;
                let len = codec.encode_into(current, &mut bytes)?;
                bytes.truncate(len);
                Ok((bytes, None))
            }
            FrameEncoding::Lz4 => {
                let mut encoder = Lz4::new().encoder(&mut self.lz4_table)?;
                let mut bytes = allocated(encoder.encoded_len(current)?)?;
                let len = encoder.encode_into(current, &mut bytes)?;
                bytes.truncate(len);
                Ok((bytes, None))
            }
            FrameEncoding::FrequencyReversible => {
                encode_frequency_region(Frequency::reversible(), self.surface, region, current)
            }
            FrameEncoding::FrequencyQuantized(quality) => encode_frequency_region(
                Frequency::quantized(quality)?,
                self.surface,
                region,
                current,
            ),
            FrameEncoding::Delta => {
                let codec = FrameDelta::new();
                let mut bytes = allocated(codec.encoded_len(previous, current)?)?;
                let len = codec.encode_into(previous, current, &mut bytes)?;
                bytes.truncate(len);
                Ok((bytes, None))
            }
        }
    }

    /// 将选中候选写入各组数据、索引与记录，更新上一帧与报告。
    fn commit(
        &mut self,
        choice: FrameChoice,
        prepared: PreparedCandidate,
        samples: &[u8],
        duration_ticks: u32,
    ) -> Result<FrameWriteReport, FrameWriteError> {
        let encoded_bytes =
            u32::try_from(prepared.encoded_bytes).map_err(|_| FrameWriteError::SizeOverflow)?;
        self.durations
            .try_reserve(1)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        self.reports
            .try_reserve(1)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        if let Some(encoding) = prepared.encoding {
            let existing_coding = self.codings.iter().position(|stored| *stored == encoding);
            let coding_index = existing_coding.unwrap_or(self.codings.len());
            let padding = aligned_padding(self.data.len(), self.input_alignment)?;
            let final_len = self
                .data
                .len()
                .checked_add(padding)
                .and_then(|len| len.checked_add(prepared.bytes.len()))
                .ok_or(FrameWriteError::SizeOverflow)?;
            let start = u32::try_from(self.data.len() + padding)
                .map_err(|_| FrameWriteError::SizeOverflow)?;
            let end = u32::try_from(final_len).map_err(|_| FrameWriteError::SizeOverflow)?;
            let mut group = UnitGroupRecord::new(
                u32::try_from(coding_index).map_err(|_| FrameWriteError::SizeOverflow)?,
                start..end,
            )?
            .with_input_alignment(self.input_alignment);
            let mut candidate_index = None;
            match &prepared.layout {
                PreparedLayout::Whole => {}
                PreparedLayout::Sparse {
                    tile_width,
                    tile_height,
                    selection,
                    index_encoding,
                    index,
                } => {
                    let index_offset = u32::try_from(self.indexes.len())
                        .map_err(|_| FrameWriteError::SizeOverflow)?;
                    group = group
                        .with_tiles(*tile_width, *tile_height)
                        .with_selection(*selection)
                        .with_index_offset(index_offset);
                    if let Some(encoding) = index_encoding {
                        group = group.with_index_encoding(*encoding);
                    }
                    candidate_index = Some(index);
                }
            }
            if matches!(
                choice.candidate().storage(),
                FrameStorage::Sparse | FrameStorage::Delta
            ) {
                group = group.with_reference(ReferenceMode::Previous);
            }

            if existing_coding.is_none() {
                self.codings
                    .try_reserve(1)
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
            }
            self.data
                .try_reserve(padding + prepared.bytes.len())
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            if let Some(index) = candidate_index {
                self.indexes
                    .try_reserve(index.len())
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
            }
            self.groups
                .try_reserve(1)
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            self.frame_group_counts
                .try_reserve(1)
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            if choice.candidate().storage().is_independent() {
                self.keyframes
                    .try_reserve(1)
                    .map_err(|_| FrameWriteError::AllocationFailed)?;
            }

            if existing_coding.is_none() {
                self.codings.push(encoding);
            }
            self.data.resize(self.data.len() + padding, 0);
            self.data.extend_from_slice(&prepared.bytes);
            if let Some(index) = candidate_index {
                self.indexes.extend_from_slice(index);
            }
            self.groups.push(group);
            self.frame_group_counts.push(1);
            if choice.candidate().storage().is_independent() {
                self.keyframes.push(choice.frame());
            }
        } else {
            self.frame_group_counts
                .try_reserve(1)
                .map_err(|_| FrameWriteError::AllocationFailed)?;
            self.frame_group_counts.push(0);
        }
        self.previous.clear();
        self.previous
            .extend_from_slice(prepared.reconstructed.as_deref().unwrap_or(samples));
        let report = FrameWriteReport {
            frame: choice.frame(),
            storage: choice.candidate().storage(),
            encoding: prepared.encoding,
            encoded_bytes,
            stored_bytes: choice.candidate().stored_bytes(),
            delta_frames: choice.delta_frames(),
        };
        self.durations.push(duration_ticks);
        self.reports.push(report);
        Ok(report)
    }
}

#[derive(Clone, Copy, Debug)]
struct TightSurface<'a> {
    surface: SurfaceDescriptor,
    bytes: &'a [u8],
}

impl<'a> TightSurface<'a> {
    /// 校验字节长度等于表面的紧凑采样长度后构造紧凑表面视图。
    ///
    /// # 错误
    /// 长度不匹配时返回 [`FrameWriteError::SampleLengthMismatch`]。
    fn new(surface: SurfaceDescriptor, bytes: &'a [u8]) -> Result<Self, FrameWriteError> {
        let expected = tight_sample_bytes(surface)?;
        if bytes.len() != expected {
            return Err(FrameWriteError::SampleLengthMismatch {
                expected,
                actual: bytes.len(),
            });
        }
        Ok(Self { surface, bytes })
    }

    /// 计算区域按平面紧凑排列后的总字节数。
    fn region_byte_len(self, region: Region) -> Result<usize, FrameWriteError> {
        let mut total = 0usize;
        for index in 0..self.surface.plane_count() {
            let plane = self.surface.plane(index).expect("surface plane");
            let projected = region.for_plane(self.surface, index)?;
            let row_bits = u64::from(projected.width()) * u64::from(plane.bits_per_element());
            let row_bytes =
                usize::try_from(row_bits.div_ceil(8)).map_err(|_| FrameWriteError::SizeOverflow)?;
            total = total
                .checked_add(
                    row_bytes
                        .checked_mul(projected.height() as usize)
                        .ok_or(FrameWriteError::SizeOverflow)?,
                )
                .ok_or(FrameWriteError::SizeOverflow)?;
        }
        Ok(total)
    }

    /// 将指定区域按平面紧凑排列拷贝到 `output`。
    fn copy_region(self, region: Region, output: &mut Vec<u8>) -> Result<(), FrameWriteError> {
        let needed = self.region_byte_len(region)?;
        output.clear();
        output
            .try_reserve(needed)
            .map_err(|_| FrameWriteError::AllocationFailed)?;
        output.resize(needed, 0);

        let mut plane_offset = 0usize;
        let mut output_offset = 0usize;
        for index in 0..self.surface.plane_count() {
            let plane = self.surface.plane(index).expect("surface plane");
            let projected = region.for_plane(self.surface, index)?;
            let stride = usize::try_from(
                plane
                    .minimum_stride()
                    .ok_or(FrameWriteError::SizeOverflow)?,
            )
            .map_err(|_| FrameWriteError::SizeOverflow)?;
            let plane_len = stride
                .checked_mul(plane.height() as usize)
                .ok_or(FrameWriteError::SizeOverflow)?;
            let start_bit = u64::from(projected.x()) * u64::from(plane.bits_per_element());
            let row_bits = u64::from(projected.width()) * u64::from(plane.bits_per_element());
            let row_bytes =
                usize::try_from(row_bits.div_ceil(8)).map_err(|_| FrameWriteError::SizeOverflow)?;
            for row in 0..projected.height() as usize {
                let source_offset = plane_offset
                    .checked_add((projected.y() as usize + row) * stride)
                    .and_then(|offset| offset.checked_add(start_bit as usize / 8))
                    .ok_or(FrameWriteError::SizeOverflow)?;
                crate::image::samples::copy(
                    &self.bytes[source_offset..],
                    (start_bit % 8) as u8,
                    &mut output[output_offset..],
                    0,
                    row_bits,
                );
                output_offset += row_bytes;
            }
            plane_offset += plane_len;
        }
        debug_assert_eq!(output_offset, needed);
        Ok(())
    }

    /// 将紧凑排列的区域样本写回目标的对应位置。
    fn replace_region(
        surface: SurfaceDescriptor,
        target: &mut [u8],
        region: Region,
        source: &[u8],
    ) -> Result<(), FrameWriteError> {
        let target_len = tight_sample_bytes(surface)?;
        if target.len() != target_len {
            return Err(FrameWriteError::SampleLengthMismatch {
                expected: target_len,
                actual: target.len(),
            });
        }
        let expected = Self {
            surface,
            bytes: &[],
        }
        .region_byte_len(region)?;
        if source.len() != expected {
            return Err(FrameWriteError::SampleLengthMismatch {
                expected,
                actual: source.len(),
            });
        }

        let mut plane_offset = 0usize;
        let mut source_offset = 0usize;
        for index in 0..surface.plane_count() {
            let plane = surface.plane(index).expect("surface plane");
            let projected = region.for_plane(surface, index)?;
            let stride = usize::try_from(
                plane
                    .minimum_stride()
                    .ok_or(FrameWriteError::SizeOverflow)?,
            )
            .map_err(|_| FrameWriteError::SizeOverflow)?;
            let plane_len = stride
                .checked_mul(plane.height() as usize)
                .ok_or(FrameWriteError::SizeOverflow)?;
            let start_bit = u64::from(projected.x()) * u64::from(plane.bits_per_element());
            let row_bits = u64::from(projected.width()) * u64::from(plane.bits_per_element());
            let row_bytes =
                usize::try_from(row_bits.div_ceil(8)).map_err(|_| FrameWriteError::SizeOverflow)?;
            for row in 0..projected.height() as usize {
                let target_offset = plane_offset
                    .checked_add((projected.y() as usize + row) * stride)
                    .and_then(|offset| offset.checked_add(start_bit as usize / 8))
                    .ok_or(FrameWriteError::SizeOverflow)?;
                crate::image::samples::copy(
                    &source[source_offset..],
                    0,
                    &mut target[target_offset..],
                    (start_bit % 8) as u8,
                    row_bits,
                );
                source_offset += row_bytes;
            }
            plane_offset += plane_len;
        }
        debug_assert_eq!(source_offset, expected);
        Ok(())
    }
}

/// 分配并清零指定长度的字节缓冲区，分配失败时转为编码错误。
fn allocated(len: usize) -> Result<Vec<u8>, FrameWriteError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| FrameWriteError::AllocationFailed)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// 计算从 `offset` 对齐到 `alignment` 所需的填充字节数，溢出错时返回错误。
fn aligned_padding(offset: usize, alignment: ByteAlignment) -> Result<usize, FrameWriteError> {
    let alignment = usize::try_from(alignment.get()).expect("u32 fits usize");
    let aligned = offset
        .checked_add(alignment - 1)
        .map(|value| value & !(alignment - 1))
        .ok_or(FrameWriteError::SizeOverflow)?;
    Ok(aligned - offset)
}

/// 计算表面的紧凑采样总字节数，溢出时返回错误。
fn tight_sample_bytes(surface: SurfaceDescriptor) -> Result<usize, FrameWriteError> {
    usize::try_from(
        surface
            .tight_byte_len()
            .ok_or(FrameWriteError::SizeOverflow)?,
    )
    .map_err(|_| FrameWriteError::SizeOverflow)
}

/// 判断表面所有平面是否都支持频域几何。
fn frequency_supported(surface: SurfaceDescriptor) -> bool {
    surface.planes().enumerate().all(|(index, plane)| {
        FrequencyGeometry::for_plane(
            surface.sample_layout(),
            index as u8,
            plane.width(),
            plane.height(),
        )
        .is_ok()
    })
}

/// 判断区域在每个平面上的投影是否都支持频域几何。
fn frequency_region_supported(surface: SurfaceDescriptor, region: Region) -> bool {
    (0..surface.plane_count()).all(|index| {
        region.for_plane(surface, index).is_ok_and(|plane| {
            FrequencyGeometry::for_plane(
                surface.sample_layout(),
                index,
                plane.width(),
                plane.height(),
            )
            .is_ok()
        })
    })
}

/// 为变化瓦片选择列表或位图编码，并生成对应的选择位图字节。
fn encode_selection(
    grid: TileGrid,
    cells: &[u32],
) -> Result<(GroupSelection, Vec<u8>), FrameWriteError> {
    if cells.len() == grid.len() {
        return Ok((GroupSelection::All, Vec::new()));
    }
    let cell_count = u32::try_from(grid.len()).map_err(|_| FrameWriteError::SizeOverflow)?;
    let list_len = UnitSelectionEncoding::List.encoded_len(cell_count, cells)?;
    let bitmap_len = UnitSelectionEncoding::Bitmap.encoded_len(cell_count, cells)?;
    let (encoding, selection, len) = if list_len <= bitmap_len {
        (
            UnitSelectionEncoding::List,
            GroupSelection::List(
                u32::try_from(cells.len()).map_err(|_| FrameWriteError::SizeOverflow)?,
            ),
            list_len,
        )
    } else {
        (
            UnitSelectionEncoding::Bitmap,
            GroupSelection::Bitmap,
            bitmap_len,
        )
    };
    let mut bytes = allocated(len)?;
    encoding.encode_into(cell_count, cells, &mut bytes)?;
    Ok((selection, bytes))
}

/// 用频域编解码器逐平面编码整帧样本；有损时同时返回重建样本。
fn encode_frequency(
    codec: Frequency,
    surface: SurfaceDescriptor,
    samples: &[u8],
) -> Result<(Vec<u8>, Option<Vec<u8>>), FrameWriteError> {
    let mut encoded_lengths = [0usize; 3];
    let mut encoded_len = 0usize;
    let mut sample_offset = 0usize;
    for (index, plane) in surface.planes().enumerate() {
        let geometry = FrequencyGeometry::for_plane(
            surface.sample_layout(),
            index as u8,
            plane.width(),
            plane.height(),
        )?;
        let sample_len = geometry.decoded_len()?;
        let sample_end = sample_offset
            .checked_add(sample_len)
            .ok_or(FrameWriteError::SizeOverflow)?;
        let len = codec.encoded_len(geometry, &samples[sample_offset..sample_end])?;
        encoded_lengths[index] = len;
        encoded_len = encoded_len
            .checked_add(len)
            .ok_or(FrameWriteError::SizeOverflow)?;
        sample_offset = sample_end;
    }
    debug_assert_eq!(sample_offset, samples.len());

    let mut encoded = allocated(encoded_len)?;
    let mut reconstructed = if codec.is_reversible() {
        None
    } else {
        Some(allocated(samples.len())?)
    };
    let mut encoded_offset = 0usize;
    sample_offset = 0;
    for (index, plane) in surface.planes().enumerate() {
        let geometry = FrequencyGeometry::for_plane(
            surface.sample_layout(),
            index as u8,
            plane.width(),
            plane.height(),
        )?;
        let sample_len = geometry.decoded_len()?;
        let sample_end = sample_offset + sample_len;
        let encoded_end = encoded_offset + encoded_lengths[index];
        codec.encode_into(
            geometry,
            &samples[sample_offset..sample_end],
            &mut encoded[encoded_offset..encoded_end],
        )?;
        if let Some(output) = &mut reconstructed {
            codec
                .plan(&encoded[encoded_offset..encoded_end], geometry)?
                .decode_into(&mut output[sample_offset..sample_end])?;
        }
        sample_offset = sample_end;
        encoded_offset = encoded_end;
    }
    Ok((encoded, reconstructed))
}

/// 用频域编解码器逐平面编码指定区域样本；有损时同时返回重建样本。
fn encode_frequency_region(
    codec: Frequency,
    surface: SurfaceDescriptor,
    region: Region,
    samples: &[u8],
) -> Result<(Vec<u8>, Option<Vec<u8>>), FrameWriteError> {
    let mut geometries = [None; 3];
    let mut encoded_lengths = [0usize; 3];
    let mut encoded_len = 0usize;
    let mut sample_offset = 0usize;
    for index in 0..surface.plane_count() {
        let plane = region.for_plane(surface, index)?;
        let geometry = FrequencyGeometry::for_plane(
            surface.sample_layout(),
            index,
            plane.width(),
            plane.height(),
        )?;
        let sample_len = geometry.decoded_len()?;
        let sample_end = sample_offset
            .checked_add(sample_len)
            .ok_or(FrameWriteError::SizeOverflow)?;
        let len = codec.encoded_len(geometry, &samples[sample_offset..sample_end])?;
        geometries[index as usize] = Some(geometry);
        encoded_lengths[index as usize] = len;
        encoded_len = encoded_len
            .checked_add(len)
            .ok_or(FrameWriteError::SizeOverflow)?;
        sample_offset = sample_end;
    }
    debug_assert_eq!(sample_offset, samples.len());

    let mut encoded = allocated(encoded_len)?;
    let mut reconstructed = if codec.is_reversible() {
        None
    } else {
        Some(allocated(samples.len())?)
    };
    let mut encoded_offset = 0usize;
    sample_offset = 0;
    for index in 0..surface.plane_count() as usize {
        let geometry = geometries[index].expect("validated region plane");
        let sample_len = geometry.decoded_len()?;
        let sample_end = sample_offset + sample_len;
        let encoded_end = encoded_offset + encoded_lengths[index];
        codec.encode_into(
            geometry,
            &samples[sample_offset..sample_end],
            &mut encoded[encoded_offset..encoded_end],
        )?;
        if let Some(output) = &mut reconstructed {
            codec
                .plan(&encoded[encoded_offset..encoded_end], geometry)?
                .decode_into(&mut output[sample_offset..sample_end])?;
        }
        sample_offset = sample_end;
        encoded_offset = encoded_end;
    }
    Ok((encoded, reconstructed))
}

/// 选择、存储或结束分区式帧序列时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameWriteError {
    AllocationFailed,
    SizeOverflow,
    AlreadyStarted,
    DeltaPolicyExceedsSequence { policy: u16, sequence: u16 },
    SampleLengthMismatch { expected: usize, actual: usize },
    TooManyFrames { expected: u32 },
    FrameCountMismatch { expected: u32, actual: u32 },
    ColorTableLengthMismatch { expected: usize, actual: usize },
    Candidate(FrameSelectionError),
    Rle(RleError),
    Pixel(PixelError),
    Lz4(Lz4Error),
    Delta(FrameDeltaError),
    Frequency(FrequencyError),
    Region(RegionError),
    TileGrid(TileGridError),
    UnitSelection(UnitSelectionError),
    UnitIndex(UnitIndexError),
    Group(crate::image::EncodedGroupError),
    Timing(FrameTimingError),
    Payload(FramesEncodeError),
}

impl From<FrameSelectionError> for FrameWriteError {
    /// 包装为候选选择错误。
    fn from(error: FrameSelectionError) -> Self {
        Self::Candidate(error)
    }
}

impl From<RleError> for FrameWriteError {
    /// 包装为 RLE 错误。
    fn from(error: RleError) -> Self {
        Self::Rle(error)
    }
}

impl From<PixelError> for FrameWriteError {
    /// 包装为像素编码错误。
    fn from(error: PixelError) -> Self {
        Self::Pixel(error)
    }
}

impl From<Lz4Error> for FrameWriteError {
    /// 包装为 LZ4 错误。
    fn from(error: Lz4Error) -> Self {
        Self::Lz4(error)
    }
}

impl From<FrameDeltaError> for FrameWriteError {
    /// 包装为帧间差分错误。
    fn from(error: FrameDeltaError) -> Self {
        Self::Delta(error)
    }
}

impl From<FrequencyError> for FrameWriteError {
    /// 包装为频域编码错误。
    fn from(error: FrequencyError) -> Self {
        Self::Frequency(error)
    }
}

impl From<RegionError> for FrameWriteError {
    /// 包装为区域错误。
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

impl From<TileGridError> for FrameWriteError {
    /// 包装为瓦片网格错误。
    fn from(error: TileGridError) -> Self {
        Self::TileGrid(error)
    }
}

impl From<UnitSelectionError> for FrameWriteError {
    /// 包装为单元选择编码错误。
    fn from(error: UnitSelectionError) -> Self {
        Self::UnitSelection(error)
    }
}

impl From<UnitIndexError> for FrameWriteError {
    /// 包装为单元索引编码错误。
    fn from(error: UnitIndexError) -> Self {
        Self::UnitIndex(error)
    }
}

impl From<crate::image::EncodedGroupError> for FrameWriteError {
    /// 包装为编码组错误。
    fn from(error: crate::image::EncodedGroupError) -> Self {
        Self::Group(error)
    }
}

impl From<FramesEncodeError> for FrameWriteError {
    /// 包装为负载编码错误。
    fn from(error: FramesEncodeError) -> Self {
        Self::Payload(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PayloadLimits,
        frames::FramesView,
        image::{ColorDescription, SampleLayout, SurfaceRequirements},
    };
    use alloc::vec;

    /// 构造测试用 4x1 RGBA8888 表面描述符。
    fn surface() -> SurfaceDescriptor {
        SurfaceDescriptor::new(4, 1, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap()
    }

    /// 验证编码器可依次选择关键帧、省略、差分与关键帧，并能精确回放。
    #[test]
    fn selects_keyframe_omission_and_delta_then_replays_exactly() {
        let sequence = FrameSequence::new(4, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(2)
            .unwrap();
        let first = [
            10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255,
        ];
        let same = first;
        let changed = [
            11, 20, 30, 255, 11, 20, 30, 255, 11, 20, 30, 255, 11, 20, 30, 255,
        ];
        let last = [
            12, 20, 30, 255, 12, 20, 30, 255, 12, 20, 30, 255, 12, 20, 30, 255,
        ];
        let profiles = FrameEncodingSet::lossless()
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false);
        let mut encoder = FramesEncoder::new(sequence, surface())
            .unwrap()
            .with_profiles(profiles)
            .unwrap();
        for frame in [&first[..], &same, &changed, &last] {
            encoder.push(frame).unwrap();
        }
        let encoded = encoder.finish().unwrap();
        assert_eq!(encoded.as_ref(), encoded.payload());
        assert_eq!(encoded.reports()[0].storage(), FrameStorage::Keyframe);
        assert_eq!(encoded.reports()[1].storage(), FrameStorage::Omitted);
        assert_eq!(encoded.reports()[2].storage(), FrameStorage::Delta);
        assert_eq!(encoded.reports()[3].storage(), FrameStorage::Keyframe);

        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        let mut groups = [None];
        let mut canvas = [0; 16];
        let mut workspace = [0; 16];
        let mut playback = frames
            .test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut groups,
                &mut canvas,
                &mut workspace,
                &mut [],
            )
            .unwrap();
        for (index, expected) in [first, same, changed, last].into_iter().enumerate() {
            let view = playback.present(index as u32).unwrap();
            assert_eq!(view.plane(0).unwrap().bytes(), &expected);
        }
    }

    /// 验证显式帧时长能往返保留，且时长为 0 的推入是原子失败。
    #[test]
    fn explicit_frame_durations_roundtrip_and_zero_is_atomic() {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let first = [
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
        ];
        let second = [
            11, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
        ];
        let mut encoder = FramesEncoder::new(sequence, surface()).unwrap();
        assert_eq!(
            encoder.push_with_duration(&first, 0),
            Err(FrameWriteError::Timing(FrameTimingError::ZeroDuration {
                frame: 0,
            }))
        );
        assert_eq!(encoder.frame_count(), 0);
        encoder.push_with_duration(&first, 40).unwrap();
        encoder.push_with_duration(&second, 75).unwrap();

        let encoded = encoder.finish().unwrap();
        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        assert_eq!(frames.frame(0).unwrap().duration_ticks(), 40);
        assert_eq!(frames.frame(1).unwrap().duration_ticks(), 75);
    }

    /// 验证组起始地址对齐，且报告包含完整的增量字节数。
    #[test]
    fn aligns_group_starts_and_reports_complete_incremental_bytes() {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_delta(false);
        let mut encoder = FramesEncoder::new(sequence, surface())
            .unwrap()
            .with_profiles(profiles)
            .unwrap()
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .unwrap();
        encoder.push(&[1; 16]).unwrap();
        encoder.push(&[2; 16]).unwrap();
        let encoded = encoder.finish().unwrap();
        assert_eq!(encoded.reports()[0].stored_bytes(), 16 + 36 + 8);
        assert_eq!(encoded.reports()[1].stored_bytes(), 48 + 16 + 36);
        #[repr(align(64))]
        struct Aligned([u8; 1024]);
        let mut aligned = Aligned([0; 1024]);
        aligned.0[..encoded.payload().len()].copy_from_slice(encoded.payload());
        let frames = FramesView::open_at(
            &aligned.0[..encoded.payload().len()],
            0,
            &PayloadLimits::HOST,
        )
        .unwrap();
        let mut slots = [None];
        let groups = frames
            .groups_into(
                1,
                &mut slots,
                &mut crate::image::CoverageBudget::new(u64::MAX),
            )
            .unwrap();
        assert_eq!(groups.len(), 1);
        assert!(slots[0].unwrap().get(0).unwrap().data_address_is_aligned());
    }

    /// 验证长度、帧数与策略校验在修改输出前完成。
    #[test]
    fn validates_lengths_counts_and_policy_before_mutating_output() {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        assert!(matches!(
            FramesEncoder::new(sequence, surface())
                .unwrap()
                .with_policy(FramePolicy::new(2)),
            Err(FrameWriteError::DeltaPolicyExceedsSequence { .. })
        ));
        let mut encoder = FramesEncoder::new(sequence, surface()).unwrap();
        assert_eq!(
            encoder.push(&[0; 15]),
            Err(FrameWriteError::SampleLengthMismatch {
                expected: 16,
                actual: 15
            })
        );
        assert_eq!(encoder.frame_count(), 0);
        encoder.push(&[0; 16]).unwrap();
        assert!(matches!(
            encoder.finish(),
            Err(FrameWriteError::FrameCountMismatch {
                expected: 2,
                actual: 1
            })
        ));
    }

    /// 验证量化后保存的是重建历史，下一次差分基于它而不是原始样本。
    #[test]
    fn quantized_history_is_reconstructed_before_the_next_delta() {
        let surface =
            SurfaceDescriptor::new(8, 8, SampleLayout::L8, ColorDescription::SRGB).unwrap();
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_raw(false)
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_quantized_frequency(10)
            .unwrap();
        let source = core::array::from_fn::<_, 64, _>(|index| (index * 37 + 11) as u8);
        let (_, reconstructed) =
            encode_frequency(Frequency::quantized(10).unwrap(), surface, &source).unwrap();
        let second: Vec<_> = reconstructed
            .unwrap()
            .into_iter()
            .map(|sample| sample.wrapping_add(1))
            .collect();
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap()
            .with_policy(FramePolicy::new(1).allow_lossy())
            .unwrap();
        encoder.push(&source).unwrap();
        encoder.push(&second).unwrap();
        let encoded = encoder.finish().unwrap();
        assert_eq!(
            encoded.reports()[0].encoding(),
            Some(FrameEncoding::FrequencyQuantized(10))
        );
        assert_eq!(encoded.reports()[1].encoding(), Some(FrameEncoding::Delta));

        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        let mut groups = [None];
        let mut canvas = [0; 64];
        let mut workspace = [0; 64];
        let mut playback = frames
            .test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut groups,
                &mut canvas,
                &mut workspace,
                &mut [],
            )
            .unwrap();
        let first = playback.present(0).unwrap().plane(0).unwrap().bytes();
        assert_ne!(first, source);
        assert_eq!(
            playback.present(1).unwrap().plane(0).unwrap().bytes(),
            &second
        );
    }

    /// 验证仅启用量化配置时需要显式允许有损策略。
    #[test]
    fn quantized_only_profile_requires_explicit_loss_policy() {
        let surface =
            SurfaceDescriptor::new(8, 8, SampleLayout::L8, ColorDescription::SRGB).unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_raw(false)
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_delta(false)
            .with_quantized_frequency(50)
            .unwrap();
        let mut encoder = FramesEncoder::new(FrameSequence::new(1, 1_000, 40).unwrap(), surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap();
        assert_eq!(
            encoder.push(&[127; 64]),
            Err(FrameWriteError::Candidate(
                FrameSelectionError::NoCandidate { frame: 0 }
            ))
        );
        assert_eq!(encoder.frame_count(), 0);
    }

    /// 验证可逆频域编码能无损往返联合 YUV 平面。
    #[test]
    fn reversible_frequency_roundtrips_joint_yuv_planes() {
        let surface = SurfaceDescriptor::new(
            4,
            4,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let sequence = FrameSequence::new(1, 1_000, 40).unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_raw(false)
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_delta(false);
        let source = core::array::from_fn::<_, 24, _>(|index| (index * 19 + 7) as u8);
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap();
        encoder.push(&source).unwrap();
        let encoded = encoder.finish().unwrap();
        assert_eq!(
            encoded.reports()[0].encoding(),
            Some(FrameEncoding::FrequencyReversible)
        );

        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        let mut groups = [None];
        let mut canvas = [0; 24];
        let mut workspace = [0; 24];
        let mut playback = frames
            .test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut groups,
                &mut canvas,
                &mut workspace,
                &mut [],
            )
            .unwrap();
        let view = playback.present(0).unwrap();
        let decoded: Vec<_> = view
            .planes()
            .flat_map(|plane| plane.rows().unwrap())
            .flatten()
            .copied()
            .collect();
        assert_eq!(decoded, source);
    }

    /// 验证稀疏原始帧只存储变化的瓦片，并能精确回放。
    #[test]
    fn sparse_raw_frame_stores_only_changed_tiles_and_replays_exactly() {
        let surface =
            SurfaceDescriptor::new(64, 64, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap();
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let profiles = raw_only_profiles();
        let first = vec![0; 64 * 64 * 4];
        let mut second = first.clone();
        let changed = surface.region(16, 32, 16, 16).unwrap();
        TightSurface::replace_region(surface, &mut second, changed, &[0x5a; 16 * 16 * 4]).unwrap();
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap()
            .with_tiles(16, 16)
            .unwrap();
        encoder.push(&first).unwrap();
        let report = encoder.push(&second).unwrap();
        assert_eq!(report.storage(), FrameStorage::Sparse);
        assert_eq!(report.encoding(), Some(FrameEncoding::Raw));
        assert_eq!(report.encoded_bytes(), 16 * 16 * 4);
        let encoded = encoder.finish().unwrap();

        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        let mut slots = [None];
        let groups = frames
            .groups_into(
                1,
                &mut slots,
                &mut crate::image::CoverageBudget::new(u64::MAX),
            )
            .unwrap();
        let group = groups.iter().next().unwrap();
        assert_eq!(group.len(), 1);
        assert_eq!(group.grid().tile_width(), 16);
        assert_eq!(group.get(0).unwrap().cell(), 9);

        let mut canvas = vec![0; second.len()];
        let mut workspace = vec![0; second.len()];
        let mut playback = frames
            .test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut slots,
                &mut canvas,
                &mut workspace,
                &mut [],
            )
            .unwrap();
        playback.present(0).unwrap();
        assert_eq!(tight_frame(playback.present(1).unwrap()), second);
    }

    /// 验证稀疏边缘瓦片使用紧凑长度编码，且单元起始对齐。
    #[test]
    fn sparse_edge_tiles_use_compact_lengths_and_aligned_unit_starts() {
        let surface =
            SurfaceDescriptor::new(40, 8, SampleLayout::L8, ColorDescription::SRGB).unwrap();
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let first = [0; 320];
        let mut second = first;
        TightSurface::replace_region(
            surface,
            &mut second,
            surface.region(0, 0, 16, 8).unwrap(),
            &[1; 128],
        )
        .unwrap();
        TightSurface::replace_region(
            surface,
            &mut second,
            surface.region(32, 0, 8, 8).unwrap(),
            &[2; 64],
        )
        .unwrap();
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(raw_only_profiles())
            .unwrap()
            .with_tiles(16, 8)
            .unwrap()
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .unwrap();
        encoder.push(&first).unwrap();
        assert_eq!(
            encoder.push(&second).unwrap().storage(),
            FrameStorage::Sparse
        );
        let encoded = encoder.finish().unwrap();

        #[repr(align(64))]
        struct Aligned([u8; 2048]);
        let mut aligned = Aligned([0; 2048]);
        aligned.0[..encoded.payload().len()].copy_from_slice(encoded.payload());
        let frames = FramesView::open_at(
            &aligned.0[..encoded.payload().len()],
            0,
            &PayloadLimits::HOST,
        )
        .unwrap();
        let mut slots = [None];
        let groups = frames
            .groups_into(
                1,
                &mut slots,
                &mut crate::image::CoverageBudget::new(u64::MAX),
            )
            .unwrap();
        let group = groups.iter().next().unwrap();
        assert_eq!(group.len(), 2);
        assert!(group.data_addresses_are_aligned());
        assert_eq!(group.get(0).unwrap().data().len(), 128);
        assert_eq!(group.get(1).unwrap().data().len(), 64);
        assert!(group.iter().all(|unit| unit.data_address_is_aligned()));
    }

    /// 验证稀疏区域能保留联合 YUV 边界与打包相邻样本。
    #[test]
    fn sparse_regions_preserve_joint_yuv_edges_and_packed_neighbours() {
        let nv12 = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let first = [0; 27];
        let mut second = first;
        TightSurface::replace_region(
            nv12,
            &mut second,
            nv12.region(4, 2, 1, 1).unwrap(),
            &[7, 8, 9],
        )
        .unwrap();
        sparse_raw_roundtrip(nv12, 4, 2, &first, &second);

        let indexed =
            SurfaceDescriptor::new(17, 2, SampleLayout::I1, ColorDescription::SRGB).unwrap();
        let first = [0b1111_0000, 0, 0, 0b0000_1111, 0, 0];
        let mut second = first;
        TightSurface::replace_region(
            indexed,
            &mut second,
            indexed.region(8, 1, 8, 1).unwrap(),
            &[0b1010_1010],
        )
        .unwrap();
        assert_eq!(second[3], first[3]);
        assert_eq!(second[4], 0b1010_1010);
        sparse_raw_roundtrip(indexed, 8, 1, &first, &second);
    }

    /// 验证量化稀疏编码的历史记录的是重建后的瓦片。
    #[test]
    fn quantized_sparse_history_tracks_the_reconstructed_tiles() {
        let surface =
            SurfaceDescriptor::new(32, 16, SampleLayout::L8, ColorDescription::SRGB).unwrap();
        let sequence = FrameSequence::new(3, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(2)
            .unwrap();
        let profiles = FrameEncodingSet::lossless()
            .with_raw(false)
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_delta(false)
            .with_quantized_frequency(35)
            .unwrap();
        let first = core::array::from_fn::<_, 512, _>(|index| (index * 29 + 7) as u8);
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(profiles)
            .unwrap()
            .with_policy(FramePolicy::new(2).allow_lossy())
            .unwrap()
            .with_tiles(16, 8)
            .unwrap();
        encoder.push(&first).unwrap();
        let mut second = encoder.previous.clone();
        TightSurface::replace_region(
            surface,
            &mut second,
            surface.region(16, 8, 16, 8).unwrap(),
            &core::array::from_fn::<_, 128, _>(|index| (index * 47 + 13) as u8),
        )
        .unwrap();
        let report = encoder.push(&second).unwrap();
        assert_eq!(report.storage(), FrameStorage::Sparse);
        assert_eq!(
            report.encoding(),
            Some(FrameEncoding::FrequencyQuantized(35))
        );
        assert_ne!(encoder.previous, second);
        let reconstructed = encoder.previous.clone();
        assert_eq!(
            encoder.push(&reconstructed).unwrap().storage(),
            FrameStorage::Omitted
        );
    }

    /// 验证每种无损稀疏编码配置都能正确回放选中的瓦片。
    #[test]
    fn every_lossless_sparse_profile_replays_the_selected_tiles() {
        let surface =
            SurfaceDescriptor::new(64, 64, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap();
        let first: Vec<_> = (0..64 * 64 * 4)
            .map(|index| (index * 73 + index / 11 + 19) as u8)
            .collect();
        let mut second = first.clone();
        TightSurface::replace_region(
            surface,
            &mut second,
            surface.region(32, 16, 16, 16).unwrap(),
            &core::array::from_fn::<_, 1024, _>(|index| (index * 31 + 5) as u8),
        )
        .unwrap();

        for encoding in [
            FrameEncoding::Rle,
            FrameEncoding::Pixel,
            FrameEncoding::Lz4,
            FrameEncoding::FrequencyReversible,
            FrameEncoding::Delta,
        ] {
            let sequence = FrameSequence::new(2, 1_000, 40)
                .unwrap()
                .with_max_delta_frames(1)
                .unwrap();
            let mut encoder = FramesEncoder::new(sequence, surface)
                .unwrap()
                .with_profiles(raw_only_profiles())
                .unwrap()
                .with_tiles(16, 16)
                .unwrap();
            encoder.push(&first).unwrap();
            encoder.profiles = only_profile(encoding);
            let report = encoder.push(&second).unwrap();
            assert_eq!(report.storage(), FrameStorage::Sparse, "{encoding:?}");
            assert_eq!(report.encoding(), Some(encoding));
            let encoded = encoder.finish().unwrap();
            let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
            let mut slots = [None];
            let mut canvas = vec![0; second.len()];
            let mut workspace = vec![0; second.len()];
            let mut playback = frames
                .test_session(
                    SurfaceRequirements::new(),
                    PayloadLimits::HOST,
                    &mut slots,
                    &mut canvas,
                    &mut workspace,
                    &mut [],
                )
                .unwrap();
            playback.present(0).unwrap();
            assert_eq!(tight_frame(playback.present(1).unwrap()), second);
        }
    }

    /// 构造仅启用原始整帧编码的测试配置。
    fn raw_only_profiles() -> FrameEncodingSet {
        FrameEncodingSet::lossless()
            .with_rle(false)
            .with_pixel(false)
            .with_lz4(false)
            .with_reversible_frequency(false)
            .with_delta(false)
    }

    /// 构造仅启用指定编码方式的测试配置。
    fn only_profile(encoding: FrameEncoding) -> FrameEncodingSet {
        FrameEncodingSet {
            raw: false,
            rle: encoding == FrameEncoding::Rle,
            pixel: encoding == FrameEncoding::Pixel,
            lz4: encoding == FrameEncoding::Lz4,
            frequency_reversible: encoding == FrameEncoding::FrequencyReversible,
            frequency_quality: None,
            delta: encoding == FrameEncoding::Delta,
        }
    }

    /// 构造稀疏原始帧序列并验证回放结果与输入一致。
    fn sparse_raw_roundtrip(
        surface: SurfaceDescriptor,
        tile_width: u32,
        tile_height: u32,
        first: &[u8],
        second: &[u8],
    ) {
        let sequence = FrameSequence::new(2, 1_000, 40)
            .unwrap()
            .with_max_delta_frames(1)
            .unwrap();
        let mut encoder = FramesEncoder::new(sequence, surface)
            .unwrap()
            .with_profiles(raw_only_profiles())
            .unwrap()
            .with_tiles(tile_width, tile_height)
            .unwrap();
        if let Some(entries) = surface.sample_layout().color_table_entries() {
            let mut rgba = vec![0; entries as usize * 4];
            for color in rgba.chunks_exact_mut(4) {
                color[3] = 255;
            }
            encoder = encoder.with_color_table(&rgba).unwrap();
        }
        encoder.push(first).unwrap();
        assert_eq!(
            encoder.push(second).unwrap().storage(),
            FrameStorage::Sparse
        );
        let encoded = encoder.finish().unwrap();
        let frames = FramesView::open(encoded.payload(), &PayloadLimits::HOST).unwrap();
        let mut slots = [None];
        let mut canvas = vec![0; second.len()];
        let mut workspace = vec![0; second.len()];
        let mut playback = frames
            .test_session(
                SurfaceRequirements::new(),
                PayloadLimits::HOST,
                &mut slots,
                &mut canvas,
                &mut workspace,
                &mut [],
            )
            .unwrap();
        playback.present(0).unwrap();
        assert_eq!(tight_frame(playback.present(1).unwrap()), second);
    }

    /// 将表面视图的各平面依次拼接为紧凑字节数组。
    fn tight_frame(view: crate::image::SurfaceView<'_>) -> Vec<u8> {
        view.planes()
            .flat_map(|plane| plane.rows().unwrap())
            .flatten()
            .copied()
            .collect()
    }
}
