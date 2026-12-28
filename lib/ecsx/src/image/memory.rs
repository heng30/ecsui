use core::ops::Range;

use super::PlaneGeometry;
use crate::ByteAlignment;
use crate::format::minimum_stride_for_bits;
use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// 编码后单个 PLANES 区段记录占用的固定字节数。
pub(crate) const PLANE_RECORD_LEN: usize = 24;

/// 附加到单个物理平面内存记录的开放标志位。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct PlaneMemoryFlags(u16);

impl PlaneMemoryFlags {
    /// 不含任何标志位的空标志集合。
    pub const NONE: Self = Self(0);

    /// 保留全部给定位（包括未定义位）构造标志集合。
    pub const fn from_bits_retain(bits: u16) -> Self {
        Self(bits)
    }

    /// 返回标志集合的原始位值。
    pub const fn bits(self) -> u16 {
        self.0
    }
}

/// 单个已解码平面的物理分配与字节布局。
///
/// 该记录不重复保存平面角色、逻辑尺寸、采样深度或子采样信息，这些值来自
/// [`PlaneGeometry`]。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaneMemoryLayout {
    allocation_width: u32,
    allocation_height: u32,
    stride: u32,
    data_offset: u32,
    alignment_log2: u8,
    flags: PlaneMemoryFlags,
}

impl PlaneMemoryLayout {
    /// 以紧凑分配的默认值启动带校验的物理布局构建器。
    pub const fn builder(plane: PlaneGeometry) -> PlaneMemoryBuilder {
        PlaneMemoryBuilder {
            plane,
            allocation_width: plane.width(),
            allocation_height: plane.height(),
            stride: None,
            data_offset: 0,
            alignment: ByteAlignment::ONE,
            flags: PlaneMemoryFlags::NONE,
        }
    }

    /// 构造 DATA 偏移为零的紧凑规范布局。
    pub fn tight(plane: PlaneGeometry) -> Result<Self, PlaneMemoryError> {
        Self::builder(plane).build()
    }

    /// 返回分配宽度，单位为平面元素。
    pub const fn allocation_width(self) -> u32 {
        self.allocation_width
    }

    /// 返回分配高度，单位为行。
    pub const fn allocation_height(self) -> u32 {
        self.allocation_height
    }

    /// 返回每行的字节跨度。
    pub const fn stride(self) -> u32 {
        self.stride
    }

    /// 相对于所属 DATA 区段或调用方缓冲区的字节偏移。
    pub const fn data_offset(self) -> u32 {
        self.data_offset
    }

    /// 返回平面起始地址所需的字节对齐。
    pub const fn required_alignment(self) -> ByteAlignment {
        match ByteAlignment::new(1u32 << self.alignment_log2) {
            Ok(alignment) => alignment,
            Err(_) => unreachable!(),
        }
    }

    /// 返回附着在该平面上的标志位。
    pub const fn flags(self) -> PlaneMemoryFlags {
        self.flags
    }

    /// 根据给定的逻辑平面重新校验该物理布局。
    pub fn validate_for(self, plane: PlaneGeometry) -> Result<(), PlaneMemoryError> {
        Self::builder(plane)
            .with_allocation_extent(self.allocation_width, self.allocation_height)
            .with_stride(self.stride)
            .with_data_offset(self.data_offset)
            .with_alignment(self.required_alignment())
            .with_flags(self.flags)
            .build()
            .map(|_| ())
    }

    /// 物理字节长度，包含行填充与补齐后的分配行。
    pub const fn byte_len(self) -> u32 {
        self.stride * self.allocation_height
    }

    /// 返回平面数据结束位置相对于存储起点的字节偏移。
    pub const fn data_end(self) -> u32 {
        self.data_offset + self.byte_len()
    }

    /// 返回平面数据占用的字节偏移区间。
    pub fn data_range(self) -> Range<u32> {
        self.data_offset..self.data_end()
    }

    /// 返回平面字节切片，即使其运行时地址不适合直接 DMA 或设备访问路径。
    pub fn bytes(self, data_section: &[u8]) -> Option<&[u8]> {
        let start = usize::try_from(self.data_offset).ok()?;
        let len = usize::try_from(self.byte_len()).ok()?;
        data_section.get(start..start.checked_add(len)?)
    }

    /// 检查该平面在文件或闪存中的承诺起始地址是否对齐。
    pub const fn file_address_is_aligned(self, data_section_offset: u32) -> bool {
        let Some(address) = data_section_offset.checked_add(self.data_offset) else {
            return false;
        };
        address % self.required_alignment().get() == 0
    }

    /// 检查运行时实际内存地址是否对齐，不把分配器行为视为格式保证。
    pub fn runtime_address_is_aligned(self, data_section: &[u8]) -> bool {
        let Some(bytes) = self.bytes(data_section) else {
            return false;
        };
        (bytes.as_ptr() as usize).is_multiple_of(
            usize::try_from(self.required_alignment().get()).expect("u32 fits usize"),
        )
    }

    /// 解码并根据推导出的逻辑平面校验一条固定宽度的 PLANES 区段记录。
    pub(crate) fn from_record(
        plane: PlaneGeometry,
        bytes: &[u8],
    ) -> Result<Self, PlaneMemoryRecordError> {
        if bytes.len() < PLANE_RECORD_LEN {
            return Err(PlaneMemoryRecordError::Truncated {
                needed: PLANE_RECORD_LEN,
                available: bytes.len(),
            });
        }
        for (relative, byte) in bytes[19..PLANE_RECORD_LEN].iter().enumerate() {
            if *byte != 0 {
                let offset = 19 + relative;
                return Err(PlaneMemoryRecordError::ReservedNonZero { offset });
            }
        }

        let allocation_width = read_u32_le(bytes, 0).expect("complete plane record");
        let allocation_height = read_u32_le(bytes, 4).expect("complete plane record");
        let stride = read_u32_le(bytes, 8).expect("complete plane record");
        let data_offset = read_u32_le(bytes, 12).expect("complete plane record");
        let flags = PlaneMemoryFlags::from_bits_retain(
            read_u16_le(bytes, 16).expect("complete plane record"),
        );
        let alignment_log2 = bytes[18];
        if alignment_log2 > 31 {
            return Err(PlaneMemoryRecordError::InvalidLayout(
                PlaneMemoryError::InvalidAlignmentLog2(alignment_log2),
            ));
        }

        Self::builder(plane)
            .with_allocation_extent(allocation_width, allocation_height)
            .with_stride(stride)
            .with_data_offset(data_offset)
            .with_alignment(
                ByteAlignment::new(1u32 << alignment_log2)
                    .expect("validated plane alignment exponent"),
            )
            .with_flags(flags)
            .build()
            .map_err(PlaneMemoryRecordError::InvalidLayout)
    }

    /// 将该物理布局编码为固定宽度的 PLANES 区段记录字节。
    pub(crate) fn encode_record(self) -> [u8; PLANE_RECORD_LEN] {
        let mut record = [0; PLANE_RECORD_LEN];
        write_u32_le(&mut record, 0, self.allocation_width);
        write_u32_le(&mut record, 4, self.allocation_height);
        write_u32_le(&mut record, 8, self.stride);
        write_u32_le(&mut record, 12, self.data_offset);
        write_u16_le(&mut record, 16, self.flags.bits());
        record[18] = self.alignment_log2;
        record
    }
}

/// 带校验的物理平面布局构建器。
#[derive(Clone, Copy, Debug)]
pub struct PlaneMemoryBuilder {
    plane: PlaneGeometry,
    allocation_width: u32,
    allocation_height: u32,
    stride: Option<u32>,
    data_offset: u32,
    alignment: ByteAlignment,
    flags: PlaneMemoryFlags,
}

impl PlaneMemoryBuilder {
    /// 设置分配宽度（平面元素数）。
    pub const fn with_allocation_width(mut self, width: u32) -> Self {
        self.allocation_width = width;
        self
    }

    /// 设置分配高度（行数）。
    pub const fn with_allocation_height(mut self, height: u32) -> Self {
        self.allocation_height = height;
        self
    }

    /// 同时设置分配宽度与高度。
    pub const fn with_allocation_extent(mut self, width: u32, height: u32) -> Self {
        self.allocation_width = width;
        self.allocation_height = height;
        self
    }

    /// 设置显式字节跨度。若省略，`build` 会根据最终分配宽度与平面采样深度推导最小跨度。
    pub const fn with_stride(mut self, stride: u32) -> Self {
        self.stride = Some(stride);
        self
    }

    /// 设置平面起始地址相对于存储起点的字节偏移。
    pub const fn with_data_offset(mut self, offset: u32) -> Self {
        self.data_offset = offset;
        self
    }

    /// 设置平面起始地址的 2 的幂字节对齐。
    pub const fn with_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// 设置附加到该平面上的标志位。
    pub const fn with_flags(mut self, flags: PlaneMemoryFlags) -> Self {
        self.flags = flags;
        self
    }

    /// 校验所有约束并生成物理布局，违反约束或尺寸溢出时返回错误。
    pub fn build(self) -> Result<PlaneMemoryLayout, PlaneMemoryError> {
        if self.allocation_width < self.plane.width() {
            return Err(PlaneMemoryError::AllocationWidthTooSmall {
                minimum: self.plane.width(),
                actual: self.allocation_width,
            });
        }
        if self.allocation_height < self.plane.height() {
            return Err(PlaneMemoryError::AllocationHeightTooSmall {
                minimum: self.plane.height(),
                actual: self.allocation_height,
            });
        }

        let minimum_stride =
            minimum_stride_for_bits(self.allocation_width, self.plane.bits_per_element())
                .ok_or(PlaneMemoryError::SizeOverflow)?;
        let stride = self.stride.unwrap_or(minimum_stride);
        if stride < minimum_stride {
            return Err(PlaneMemoryError::StrideTooSmall {
                minimum: minimum_stride,
                actual: stride,
            });
        }
        let byte_len = stride
            .checked_mul(self.allocation_height)
            .ok_or(PlaneMemoryError::SizeOverflow)?;
        self.data_offset
            .checked_add(byte_len)
            .ok_or(PlaneMemoryError::SizeOverflow)?;

        if !self.data_offset.is_multiple_of(self.alignment.get()) {
            return Err(PlaneMemoryError::DataOffsetUnaligned {
                offset: self.data_offset,
                alignment: self.alignment,
            });
        }

        Ok(PlaneMemoryLayout {
            allocation_width: self.allocation_width,
            allocation_height: self.allocation_height,
            stride,
            data_offset: self.data_offset,
            alignment_log2: self.alignment.log2(),
            flags: self.flags,
        })
    }
}

/// 单个派生平面的物理内存布局无效。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlaneMemoryError {
    AllocationWidthTooSmall {
        minimum: u32,
        actual: u32,
    },
    AllocationHeightTooSmall {
        minimum: u32,
        actual: u32,
    },
    StrideTooSmall {
        minimum: u32,
        actual: u32,
    },
    InvalidAlignmentLog2(u8),
    DataOffsetUnaligned {
        offset: u32,
        alignment: ByteAlignment,
    },
    SizeOverflow,
}

/// 解码 PLANES 区段记录时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlaneMemoryRecordError {
    Truncated { needed: usize, available: usize },
    ReservedNonZero { offset: usize },
    InvalidLayout(PlaneMemoryError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ColorDescription;
    use crate::image::{SampleLayout, SurfaceDescriptor};

    /// 构造指定宽高的 RGBA8888 主平面几何信息，供测试使用。
    fn rgba_plane(width: u32, height: u32) -> PlaneGeometry {
        SampleLayout::RGBA8888
            .plane_geometry(width, height, 0)
            .unwrap()
    }

    /// 验证紧凑布局沿用共享的最小步长并得到预期字节范围。
    #[test]
    fn tight_layout_uses_the_shared_minimum_stride() {
        let plane = rgba_plane(13, 7);
        let memory = PlaneMemoryLayout::tight(plane).unwrap();
        assert_eq!(memory.allocation_width(), 13);
        assert_eq!(memory.allocation_height(), 7);
        assert_eq!(memory.stride(), 52);
        assert_eq!(memory.byte_len(), 364);
        assert_eq!(memory.data_range(), 0..364);
        assert_eq!(memory.required_alignment(), 1);
    }

    /// 验证带填充的 GPU 布局保持逻辑尺寸与分配尺寸分离，并正确检查文件地址对齐。
    #[test]
    fn padded_gpu_layout_keeps_logical_and_allocation_geometry_separate() {
        let surface =
            SurfaceDescriptor::new(319, 181, SampleLayout::RGBA8888, ColorDescription::SRGB)
                .unwrap();
        let memory = PlaneMemoryLayout::builder(surface.plane(0).unwrap())
            .with_allocation_extent(320, 192)
            .with_stride(1_280)
            .with_data_offset(64)
            .with_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap();

        assert_eq!((surface.width(), surface.height()), (319, 181));
        assert_eq!(
            (memory.allocation_width(), memory.allocation_height()),
            (320, 192)
        );
        assert_eq!(memory.stride(), 1_280);
        assert_eq!(memory.data_range(), 64..245_824);
        assert!(memory.file_address_is_aligned(128));
        assert!(!memory.file_address_is_aligned(132));
    }

    /// 验证构建器拒绝每一种无效的物理约束。
    #[test]
    fn builder_rejects_every_invalid_physical_constraint() {
        let plane = rgba_plane(319, 181);
        assert_eq!(
            PlaneMemoryLayout::builder(plane)
                .with_allocation_width(318)
                .build(),
            Err(PlaneMemoryError::AllocationWidthTooSmall {
                minimum: 319,
                actual: 318,
            })
        );
        assert_eq!(
            PlaneMemoryLayout::builder(plane)
                .with_allocation_height(180)
                .build(),
            Err(PlaneMemoryError::AllocationHeightTooSmall {
                minimum: 181,
                actual: 180,
            })
        );
        assert_eq!(
            PlaneMemoryLayout::builder(plane).with_stride(1_275).build(),
            Err(PlaneMemoryError::StrideTooSmall {
                minimum: 1_276,
                actual: 1_275,
            })
        );
        assert!(crate::ByteAlignment::new(48).is_err());
        assert_eq!(
            PlaneMemoryLayout::builder(plane)
                .with_alignment(crate::ByteAlignment::new(64).unwrap())
                .with_data_offset(32)
                .build(),
            Err(PlaneMemoryError::DataOffsetUnaligned {
                offset: 32,
                alignment: crate::ByteAlignment::new(64).unwrap(),
            })
        );
    }

    /// 验证尺寸溢出会在布局生成前被拒绝。
    #[test]
    fn overflow_is_rejected_before_a_layout_exists() {
        let plane = SampleLayout::P016
            .plane_geometry(u32::MAX, u32::MAX, 1)
            .unwrap();
        assert_eq!(
            PlaneMemoryLayout::builder(plane).build(),
            Err(PlaneMemoryError::SizeOverflow)
        );
    }

    /// 验证记录往返编码只保留物理字段并清零保留字节。
    #[test]
    fn record_round_trip_preserves_only_physical_fields() {
        let plane = SampleLayout::P010.plane_geometry(319, 181, 1).unwrap();
        let memory = PlaneMemoryLayout::builder(plane)
            .with_allocation_extent(160, 96)
            .with_stride(640)
            .with_data_offset(1_280)
            .with_alignment(crate::ByteAlignment::new(256).unwrap())
            .with_flags(PlaneMemoryFlags::from_bits_retain(0xa501))
            .build()
            .unwrap();
        let bytes = memory.encode_record();
        assert_eq!(PlaneMemoryLayout::from_record(plane, &bytes), Ok(memory));
        assert_eq!(&bytes[19..], &[0; 5]);
    }

    /// 验证记录长度边界与保留字节都被严格检查。
    #[test]
    fn record_boundaries_and_reserved_bytes_are_checked() {
        let plane = rgba_plane(2, 2);
        let memory = PlaneMemoryLayout::tight(plane).unwrap();
        let bytes = memory.encode_record();

        for available in 0..PLANE_RECORD_LEN {
            assert_eq!(
                PlaneMemoryLayout::from_record(plane, &bytes[..available]),
                Err(PlaneMemoryRecordError::Truncated {
                    needed: PLANE_RECORD_LEN,
                    available,
                })
            );
        }
        for offset in 19..PLANE_RECORD_LEN {
            let mut reserved = bytes;
            reserved[offset] = 1;
            assert_eq!(
                PlaneMemoryLayout::from_record(plane, &reserved),
                Err(PlaneMemoryRecordError::ReservedNonZero { offset })
            );
        }
    }

    /// 验证文件地址对齐与运行时地址对齐互不依赖。
    #[test]
    fn file_and_runtime_alignment_are_independent() {
        #[repr(align(64))]
        struct Aligned([u8; 128]);

        let plane = SampleLayout::A8.plane_geometry(16, 4, 0).unwrap();
        let memory = PlaneMemoryLayout::builder(plane)
            .with_stride(16)
            .with_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap();
        let aligned = Aligned([0; 128]);
        assert!(memory.runtime_address_is_aligned(&aligned.0));
        assert!(!memory.runtime_address_is_aligned(&aligned.0[1..]));
        assert!(memory.file_address_is_aligned(0));
        assert!(!memory.file_address_is_aligned(1));
        assert_eq!(memory.bytes(&aligned.0).map(<[u8]>::len), Some(64));
    }
}
