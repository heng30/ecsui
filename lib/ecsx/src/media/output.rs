use crate::{
    crc32::Crc32,
    media::{
        DataIntegrity, MEDIA_HEADER_LEN, MEDIA_SECTION_LEN, MediaSectionFlags, MediaSectionKind,
    },
    wire::{write_u16_le, write_u32_le},
};

enum Destination<'a> {
    Buffer(&'a mut [u8]),
    Comparison { bytes: &'a [u8], equal: bool },
}

enum ChecksumScope {
    Metadata,
    WholeData,
    IndexedData,
}

pub(crate) struct PayloadOutput<'a> {
    destination: Destination<'a>,
    cursor: usize,
    crc: Crc32,
    metadata_crc: Crc32,
    scope: ChecksumScope,
    indexed_integrity: bool,
}

impl<'a> PayloadOutput<'a> {
    /// 创建写入调用方缓冲区的输出状态，初始化游标与校验和。
    pub(crate) fn buffer(bytes: &'a mut [u8]) -> Self {
        Self {
            destination: Destination::Buffer(bytes),
            cursor: 0,
            crc: Crc32::new(),
            metadata_crc: Crc32::new(),
            scope: ChecksumScope::Metadata,
            indexed_integrity: false,
        }
    }

    /// 创建与给定字节进行逐字节比较的输出状态，初始比较结果为相等。
    pub(crate) fn comparison(bytes: &'a [u8]) -> Self {
        Self {
            destination: Destination::Comparison { bytes, equal: true },
            cursor: 0,
            crc: Crc32::new(),
            metadata_crc: Crc32::new(),
            scope: ChecksumScope::Metadata,
            indexed_integrity: false,
        }
    }

    /// 写入头部的前四个字节，并将游标定位到完整头部之后。
    pub(crate) fn header(&mut self, bytes: &[u8; MEDIA_HEADER_LEN]) {
        self.write(&bytes[..4]);
        self.cursor = MEDIA_HEADER_LEN;
    }

    /// 返回当前写入游标位置。
    pub(crate) fn position(&self) -> usize {
        self.cursor
    }

    /// 将后续写入的校验和范围切换为元数据。
    pub(crate) fn begin_metadata(&mut self) {
        self.scope = ChecksumScope::Metadata;
    }

    /// 根据数据完整性模式将后续写入的校验和范围切换为整个 DATA 或索引数据。
    pub(crate) fn begin_data(&mut self, integrity: DataIntegrity<'_>) {
        self.indexed_integrity = integrity.partitions().is_some();
        self.scope = match integrity {
            DataIntegrity::Whole => ChecksumScope::WholeData,
            DataIntegrity::Indexed(_) => ChecksumScope::IndexedData,
        };
    }

    /// 在指定偏移处写入或比较字节；比较模式只更新是否相等标志。
    fn write_at(&mut self, offset: usize, bytes: &[u8]) {
        let end = offset + bytes.len();
        match &mut self.destination {
            Destination::Buffer(out) => out[offset..end].copy_from_slice(bytes),
            Destination::Comparison {
                bytes: candidate,
                equal,
            } => {
                *equal &= candidate[offset..end] == *bytes;
            }
        }
    }

    /// 在游标处写入或比较字节，按当前范围更新校验和并推进游标。
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.write_at(self.cursor, bytes);
        match self.scope {
            ChecksumScope::WholeData => self.crc.update(bytes),
            ChecksumScope::Metadata => self.metadata_crc.update(bytes),
            ChecksumScope::IndexedData => {}
        }
        self.cursor += bytes.len();
    }

    /// 用零字节填充到指定偏移，游标不能超过该偏移。
    pub(crate) fn pad_to(&mut self, offset: usize) {
        debug_assert!(self.cursor <= offset);
        const ZERO: [u8; 64] = [0; 64];
        while self.cursor < offset {
            self.write(&ZERO[..(offset - self.cursor).min(ZERO.len())]);
        }
    }

    /// 写入一条必需区段的目录记录，包含类型、偏移和大小。
    pub(crate) fn section(&mut self, kind: MediaSectionKind, offset: usize, size: usize) {
        let mut entry = [0; MEDIA_SECTION_LEN];
        write_u16_le(&mut entry, 0, kind.raw());
        write_u16_le(&mut entry, 2, MediaSectionFlags::REQUIRED.bits());
        write_u32_le(&mut entry, 4, offset as u32);
        write_u32_le(&mut entry, 8, size as u32);
        self.write(&entry);
    }

    /// 补写校验和尾部并回填元数据校验和；比较模式下返回是否完全一致。
    pub(crate) fn finish(mut self) -> bool {
        if !self.indexed_integrity {
            let crc = core::mem::replace(&mut self.crc, Crc32::new()).finish();
            self.begin_metadata();
            self.write(&crc.to_le_bytes());
        }
        let metadata_crc = core::mem::replace(&mut self.metadata_crc, Crc32::new()).finish();
        self.write_at(4, &metadata_crc.to_le_bytes());
        match self.destination {
            Destination::Buffer(_) => true,
            Destination::Comparison { equal, .. } => equal,
        }
    }
}
