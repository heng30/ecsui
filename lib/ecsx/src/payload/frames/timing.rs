use crate::wire::read_u32_le;
#[cfg(test)]
use crate::wire::write_u32_le;

/// FRAME_TIMING 区段头部的字节长度（1 字节编码标识加 3 字节零填充）。
pub(crate) const FRAME_TIMING_HEADER_LEN: usize = 4;
/// 稀疏条目占用的字节数（4 字节帧序号加 4 字节时长）。
const SPARSE_ENTRY_LEN: usize = 8;

/// 非空 FRAME_TIMING 区段所选的物理编码表示。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameTimingEncoding {
    Dense,
    Sparse,
}

/// 已校验的规范逐帧时长覆盖表的借用视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameTiming<'a> {
    body: &'a [u8],
    frame_count: u32,
    default_duration_ticks: u32,
    encoding: FrameTimingEncoding,
}

/// 在紧凑与稀疏两种时长列之间选择较小者的编写视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameTimingAsset<'a> {
    durations: &'a [u32],
    default_duration_ticks: u32,
    override_count: usize,
    encoding: Option<FrameTimingEncoding>,
}

impl<'a> FrameTiming<'a> {
    /// 解析并校验 FRAME_TIMING 区段载荷，返回借用视图。
    ///
    /// # 参数
    /// - `bytes`: 完整的区段载荷字节，头部 1 字节为编码标识，随后 3 字节必须为零。
    /// - `frame_count`: 序列总帧数，必须非零。
    /// - `default_duration_ticks`: 每帧默认时长（tick），必须非零。
    ///
    /// # 返回值
    /// 校验通过时返回 `Ok`，视图携带规范化后的编码方式与覆盖表。
    ///
    /// # 错误
    /// 帧数为零返回 `EmptySequence`，默认时长为零返回 `ZeroDefaultDuration`，
    /// 头部不足、保留字节非零或编码未知时返回相应错误；紧凑或稀疏主体长度不符、
    /// 帧序号越界或乱序、时长为零、稀疏表出现冗余默认值、没有任何覆盖以及
    /// 未使用最优编码时也会返回错误；长度或尺寸计算溢出返回 `SizeOverflow`。
    pub fn open(
        bytes: &'a [u8],
        frame_count: u32,
        default_duration_ticks: u32,
    ) -> Result<Self, FrameTimingError> {
        if frame_count == 0 {
            return Err(FrameTimingError::EmptySequence);
        }
        if default_duration_ticks == 0 {
            return Err(FrameTimingError::ZeroDefaultDuration);
        }
        let header = bytes
            .get(..FRAME_TIMING_HEADER_LEN)
            .ok_or(FrameTimingError::Truncated {
                needed: FRAME_TIMING_HEADER_LEN,
                available: bytes.len(),
            })?;
        if header[1..] != [0; 3] {
            return Err(FrameTimingError::NonCanonicalHeader);
        }
        let encoding = match header[0] {
            0 => FrameTimingEncoding::Dense,
            1 => FrameTimingEncoding::Sparse,
            value => return Err(FrameTimingError::UnknownEncoding(value)),
        };
        let body = &bytes[FRAME_TIMING_HEADER_LEN..];
        let dense_len = dense_body_len(frame_count)?;
        let override_count = match encoding {
            FrameTimingEncoding::Dense => {
                if body.len() != dense_len {
                    return Err(FrameTimingError::InvalidDenseLength {
                        expected: dense_len,
                        actual: body.len(),
                    });
                }
                let mut count = 0;
                for frame in 0..frame_count {
                    let duration = read_dense(body, frame).ok_or(FrameTimingError::SizeOverflow)?;
                    validate_duration(frame, duration)?;
                    count += usize::from(duration != default_duration_ticks);
                }
                count
            }
            FrameTimingEncoding::Sparse => {
                if body.is_empty() || !body.len().is_multiple_of(SPARSE_ENTRY_LEN) {
                    return Err(FrameTimingError::InvalidSparseLength(body.len()));
                }
                let mut previous = None;
                for entry in body.chunks_exact(SPARSE_ENTRY_LEN) {
                    let frame = read_u32_le(entry, 0).expect("complete timing entry");
                    let duration = read_u32_le(entry, 4).expect("complete timing entry");
                    if frame >= frame_count {
                        return Err(FrameTimingError::FrameOutOfBounds { frame, frame_count });
                    }
                    if previous.is_some_and(|previous| frame <= previous) {
                        return Err(FrameTimingError::FramesOutOfOrder {
                            previous: previous.unwrap(),
                            next: frame,
                        });
                    }
                    validate_duration(frame, duration)?;
                    if duration == default_duration_ticks {
                        return Err(FrameTimingError::RedundantDefault { frame });
                    }
                    previous = Some(frame);
                }
                body.len() / SPARSE_ENTRY_LEN
            }
        };
        if override_count == 0 {
            return Err(FrameTimingError::NoOverrides);
        }
        let best = preferred_encoding(frame_count, override_count)?;
        if encoding != best {
            return Err(FrameTimingError::NonCanonicalEncoding {
                expected: best,
                actual: encoding,
            });
        }
        Ok(Self {
            body,
            frame_count,
            default_duration_ticks,
            encoding,
        })
    }

    /// 返回序列声明的总帧数。
    pub const fn frame_count(self) -> u32 {
        self.frame_count
    }

    /// 返回区段采用的规范编码方式。
    pub const fn encoding(self) -> FrameTimingEncoding {
        self.encoding
    }

    /// 查询指定帧的时长（tick）。
    ///
    /// # 参数
    /// - `frame`: 从 0 开始的帧序号。
    ///
    /// # 返回值
    /// 帧号越界时返回 `None`；紧凑编码直接读取表项，稀疏编码未覆盖的帧返回默认时长。
    pub fn duration(self, frame: u32) -> Option<u32> {
        if frame >= self.frame_count {
            return None;
        }
        match self.encoding {
            FrameTimingEncoding::Dense => read_dense(self.body, frame),
            FrameTimingEncoding::Sparse => self
                .sparse_duration(frame)
                .or(Some(self.default_duration_ticks)),
        }
    }

    /// 计算完整一轮循环的总时长（tick）。
    ///
    /// # Panic
    /// 内部依赖已校验的时长表，若不变式被破坏会 panic。
    pub(crate) fn cycle_duration_ticks(self) -> u64 {
        match self.encoding {
            FrameTimingEncoding::Dense => (0..self.frame_count)
                .map(|frame| {
                    u64::from(read_dense(self.body, frame).expect("validated dense duration"))
                })
                .sum(),
            FrameTimingEncoding::Sparse => {
                let mut total =
                    u128::from(self.frame_count) * u128::from(self.default_duration_ticks);
                for entry in self.body.chunks_exact(SPARSE_ENTRY_LEN) {
                    let duration = read_u32_le(entry, 4).expect("validated sparse duration");
                    total = total + u128::from(duration) - u128::from(self.default_duration_ticks);
                }
                u64::try_from(total).expect("u32 frame counts and durations fit u64")
            }
        }
    }

    /// 把一轮循环内的已过 tick 数定位为帧序号与该帧内的偏移 tick。
    ///
    /// # 参数
    /// - `elapsed_ticks`: 从循环起点算起的 tick 数。
    ///
    /// # 返回值
    /// 超出或等于循环总时长时返回 `None`，否则返回 `(帧序号, 帧内偏移)`。
    ///
    /// # Panic
    /// 内部依赖已校验的时长表，若不变式被破坏会 panic。
    pub(crate) fn locate(self, elapsed_ticks: u64) -> Option<(u32, u32)> {
        if elapsed_ticks >= self.cycle_duration_ticks() {
            return None;
        }
        match self.encoding {
            FrameTimingEncoding::Dense => {
                let mut remaining = elapsed_ticks;
                for frame in 0..self.frame_count {
                    let duration =
                        u64::from(read_dense(self.body, frame).expect("validated dense duration"));
                    if remaining < duration {
                        return Some((frame, remaining as u32));
                    }
                    remaining -= duration;
                }
                unreachable!("validated durations cover one complete cycle")
            }
            FrameTimingEncoding::Sparse => self.locate_sparse(elapsed_ticks),
        }
    }

    /// 在稀疏编码下定位已过 tick 对应的帧序号与帧内偏移。
    ///
    /// # 参数
    /// - `remaining`: 从循环起点算起的 tick 数，调用方需保证其小于一轮总时长。
    ///
    /// # 返回值
    /// 始终返回 `Some((帧序号, 帧内偏移))`，保留 `Option` 仅为与 `locate` 接口一致。
    ///
    /// # Panic
    /// 内部依赖已校验的稀疏条目与默认时长，若不变式被破坏会 panic。
    fn locate_sparse(self, mut remaining: u64) -> Option<(u32, u32)> {
        let default = u64::from(self.default_duration_ticks);
        let mut frame = 0u32;
        for entry in self.body.chunks_exact(SPARSE_ENTRY_LEN) {
            let override_frame = read_u32_le(entry, 0).expect("validated sparse frame");
            let default_run = u64::from(override_frame - frame) * default;
            if remaining < default_run {
                let offset = u32::try_from(remaining / default)
                    .expect("default run offset fits frame ordinal");
                return Some((frame + offset, (remaining % default) as u32));
            }
            remaining -= default_run;

            let duration = u64::from(read_u32_le(entry, 4).expect("validated sparse duration"));
            if remaining < duration {
                return Some((override_frame, remaining as u32));
            }
            remaining -= duration;
            frame = override_frame + 1;
        }

        let offset =
            u32::try_from(remaining / default).expect("default tail offset fits frame ordinal");
        Some((frame + offset, (remaining % default) as u32))
    }

    /// 在稀疏条目中二分查找指定帧的覆盖时长。
    ///
    /// # 参数
    /// - `frame`: 从 0 开始的帧序号。
    ///
    /// # 返回值
    /// 命中时返回 `Some(时长 tick)`，该帧未被覆盖时返回 `None`。
    fn sparse_duration(self, frame: u32) -> Option<u32> {
        let mut left = 0usize;
        let mut right = self.body.len() / SPARSE_ENTRY_LEN;
        while left < right {
            let middle = left + (right - left) / 2;
            let entry = &self.body[middle * SPARSE_ENTRY_LEN..][..SPARSE_ENTRY_LEN];
            match read_u32_le(entry, 0)?.cmp(&frame) {
                core::cmp::Ordering::Less => left = middle + 1,
                core::cmp::Ordering::Greater => right = middle,
                core::cmp::Ordering::Equal => return read_u32_le(entry, 4),
            }
        }
        None
    }
}

impl<'a> FrameTimingAsset<'a> {
    /// 根据逐帧时长数组与默认时长构造编写视图，并预先选定规范编码。
    ///
    /// # 参数
    /// - `durations`: 每帧时长（tick），不能为空。
    /// - `default_duration_ticks`: 每帧默认时长（tick），必须非零。
    ///
    /// # 错误
    /// 数组为空返回 `EmptySequence`，默认时长为零返回 `ZeroDefaultDuration`，
    /// 数组长度超出 `u32` 或编码长度计算溢出返回 `SizeOverflow`，
    /// 任意帧时长为零返回 `ZeroDuration`。
    pub(super) fn new(
        durations: &'a [u32],
        default_duration_ticks: u32,
    ) -> Result<Self, FrameTimingError> {
        if durations.is_empty() {
            return Err(FrameTimingError::EmptySequence);
        }
        if default_duration_ticks == 0 {
            return Err(FrameTimingError::ZeroDefaultDuration);
        }
        u32::try_from(durations.len()).map_err(|_| FrameTimingError::SizeOverflow)?;
        let mut override_count = 0;
        for (frame, &duration) in durations.iter().enumerate() {
            validate_duration(frame as u32, duration)?;
            override_count += usize::from(duration != default_duration_ticks);
        }
        let encoding = if override_count == 0 {
            None
        } else {
            Some(preferred_encoding(durations.len() as u32, override_count)?)
        };
        Ok(Self {
            durations,
            default_duration_ticks,
            override_count,
            encoding,
        })
    }

    /// 当每帧都使用序列默认时长且不输出区段时返回 true。
    pub(super) const fn is_empty(self) -> bool {
        self.encoding.is_none()
    }

    /// 返回预先选定的编码方式；所有帧都等于默认时长时为 `None`。
    pub(super) const fn encoding(self) -> Option<FrameTimingEncoding> {
        self.encoding
    }

    /// 返回构造时传入的逐帧时长数组。
    pub(crate) const fn durations(self) -> &'a [u32] {
        self.durations
    }

    /// 返回每帧默认时长（tick）。
    pub(crate) const fn default_duration_ticks(self) -> u32 {
        self.default_duration_ticks
    }

    /// 返回按当前编码输出该区段所需的字节长度；不输出区段时为 0。
    pub(super) fn encoded_len(self) -> usize {
        match self.encoding {
            None => 0,
            Some(FrameTimingEncoding::Dense) => FRAME_TIMING_HEADER_LEN + self.durations.len() * 4,
            Some(FrameTimingEncoding::Sparse) => {
                FRAME_TIMING_HEADER_LEN + self.override_count * SPARSE_ENTRY_LEN
            }
        }
    }

    /// 把规范 FRAME_TIMING 区段写入 `output` 开头并返回写入字节数。
    ///
    /// # 参数
    /// - `output`: 输出缓冲区，长度至少为 `encoded_len`。
    ///
    /// # 返回值
    /// 实际写出的字节数；无需输出区段时为 0。
    ///
    /// # Panic
    /// `output` 长度不足时 assert 触发 panic。
    #[cfg(test)]
    pub(super) fn encode_into(self, output: &mut [u8]) -> usize {
        let needed = self.encoded_len();
        assert!(output.len() >= needed);
        let Some(encoding) = self.encoding else {
            return 0;
        };
        output[..needed].fill(0);
        output[0] = match encoding {
            FrameTimingEncoding::Dense => 0,
            FrameTimingEncoding::Sparse => 1,
        };
        let mut cursor = FRAME_TIMING_HEADER_LEN;
        for (frame, &duration) in self.durations.iter().enumerate() {
            if encoding == FrameTimingEncoding::Sparse && duration == self.default_duration_ticks {
                continue;
            }
            if encoding == FrameTimingEncoding::Sparse {
                write_u32_le(&mut output[..needed], cursor, frame as u32);
                cursor += 4;
            }
            write_u32_le(&mut output[..needed], cursor, duration);
            cursor += 4;
        }
        debug_assert_eq!(cursor, needed);
        needed
    }
}

/// 在给定帧数与非默认覆盖数下选择更小的规范编码（相同时选紧凑）。
///
/// # 错误
/// 帧数或覆盖数换算成字节长度溢出时返回 `SizeOverflow`。
fn preferred_encoding(
    frame_count: u32,
    override_count: usize,
) -> Result<FrameTimingEncoding, FrameTimingError> {
    let dense = dense_body_len(frame_count)?;
    let sparse = override_count
        .checked_mul(SPARSE_ENTRY_LEN)
        .ok_or(FrameTimingError::SizeOverflow)?;
    Ok(if sparse < dense {
        FrameTimingEncoding::Sparse
    } else {
        FrameTimingEncoding::Dense
    })
}

/// 计算紧凑编码主体所需字节数（每帧 4 字节）。
///
/// # 错误
/// 帧数无法换算为 `usize` 或乘以 4 溢出时返回 `SizeOverflow`。
fn dense_body_len(frame_count: u32) -> Result<usize, FrameTimingError> {
    usize::try_from(frame_count)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or(FrameTimingError::SizeOverflow)
}

/// 从紧凑编码主体读取指定帧的 4 字节小端时长。
///
/// # 返回值
/// 读取成功返回 `Some(时长)`，帧号换算或偏移越界时返回 `None`。
fn read_dense(bytes: &[u8], frame: u32) -> Option<u32> {
    read_u32_le(bytes, usize::try_from(frame).ok()?.checked_mul(4)?)
}

/// 校验单帧时长非零。
///
/// # 错误
/// 时长为零时返回 `ZeroDuration`。
fn validate_duration(frame: u32, duration: u32) -> Result<(), FrameTimingError> {
    if duration == 0 {
        Err(FrameTimingError::ZeroDuration { frame })
    } else {
        Ok(())
    }
}

/// 读取或写出逐帧时长覆盖时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameTimingError {
    Truncated {
        needed: usize,
        available: usize,
    },
    EmptySequence,
    ZeroDefaultDuration,
    UnknownEncoding(u8),
    NonCanonicalHeader,
    InvalidDenseLength {
        expected: usize,
        actual: usize,
    },
    InvalidSparseLength(usize),
    FrameOutOfBounds {
        frame: u32,
        frame_count: u32,
    },
    FramesOutOfOrder {
        previous: u32,
        next: u32,
    },
    ZeroDuration {
        frame: u32,
    },
    RedundantDefault {
        frame: u32,
    },
    NoOverrides,
    NonCanonicalEncoding {
        expected: FrameTimingEncoding,
        actual: FrameTimingEncoding,
    },
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证所有帧都等于默认时长时资产视为空，编码长度为 0 且不写出任何字节。
    #[test]
    fn all_default_durations_omit_the_section() {
        let asset = FrameTimingAsset::new(&[40, 40, 40], 40).unwrap();
        assert!(asset.is_empty());
        assert_eq!(asset.encoded_len(), 0);
        assert_eq!(asset.encode_into(&mut []), 0);
    }

    /// 验证稀疏编码在含默认帧的序列上往返一致，越界帧查询返回 `None`。
    #[test]
    fn sparse_overrides_roundtrip_and_default_missing_frames() {
        let durations = [40, 80, 40, 40, 120];
        let asset = FrameTimingAsset::new(&durations, 40).unwrap();
        assert_eq!(asset.encoding(), Some(FrameTimingEncoding::Sparse));
        let mut bytes = [0; 20];
        let len = asset.encode_into(&mut bytes);
        assert_eq!(len, 20);
        let timing = FrameTiming::open(&bytes[..len], 5, 40).unwrap();
        assert_eq!(timing.encoding(), FrameTimingEncoding::Sparse);
        for (frame, duration) in durations.into_iter().enumerate() {
            assert_eq!(timing.duration(frame as u32), Some(duration));
        }
        assert_eq!(timing.duration(5), None);
    }

    /// 验证稀疏时间线能跳过覆盖帧前后的默认时长连续帧，并正确定位覆盖帧边界与循环末尾。
    #[test]
    fn sparse_timeline_skips_default_runs_around_overrides() {
        let mut durations = [10; 1_000];
        durations[500] = 25;
        let asset = FrameTimingAsset::new(&durations, 10).unwrap();
        assert_eq!(asset.encoding(), Some(FrameTimingEncoding::Sparse));
        let mut bytes = [0; 12];
        let len = asset.encode_into(&mut bytes);
        let timing = FrameTiming::open(&bytes[..len], 1_000, 10).unwrap();

        assert_eq!(timing.cycle_duration_ticks(), 10_015);
        assert_eq!(timing.locate(4_999), Some((499, 9)));
        assert_eq!(timing.locate(5_000), Some((500, 0)));
        assert_eq!(timing.locate(5_024), Some((500, 24)));
        assert_eq!(timing.locate(5_025), Some((501, 0)));
        assert_eq!(timing.locate(10_014), Some((999, 9)));
        assert_eq!(timing.locate(10_015), None);
    }

    /// 验证紧凑与稀疏长度相同时选择紧凑编码并能往返读取。
    #[test]
    fn dense_column_wins_ties_and_roundtrips() {
        let durations = [20, 40, 60, 40];
        let asset = FrameTimingAsset::new(&durations, 40).unwrap();
        assert_eq!(asset.encoding(), Some(FrameTimingEncoding::Dense));
        let mut bytes = [0; 20];
        asset.encode_into(&mut bytes);
        let timing = FrameTiming::open(&bytes, 4, 40).unwrap();
        assert_eq!(timing.encoding(), FrameTimingEncoding::Dense);
        assert_eq!(timing.duration(2), Some(60));
    }

    /// 验证非最小紧凑编码与稀疏表中的冗余默认值都被拒绝。
    #[test]
    fn nonminimal_and_redundant_wire_forms_are_rejected() {
        let mut dense = [0; 24];
        for (index, duration) in [40, 40, 80, 40, 40].into_iter().enumerate() {
            write_u32_le(&mut dense, FRAME_TIMING_HEADER_LEN + index * 4, duration);
        }
        assert_eq!(
            FrameTiming::open(&dense, 5, 40),
            Err(FrameTimingError::NonCanonicalEncoding {
                expected: FrameTimingEncoding::Sparse,
                actual: FrameTimingEncoding::Dense,
            })
        );

        let mut sparse = [0; 12];
        sparse[0] = 1;
        write_u32_le(&mut sparse, 4, 2);
        write_u32_le(&mut sparse, 8, 40);
        assert_eq!(
            FrameTiming::open(&sparse, 5, 40),
            Err(FrameTimingError::RedundantDefault { frame: 2 })
        );
    }

    /// 验证帧序号乱序的稀疏表被拒绝。
    #[test]
    fn malformed_tables_are_rejected() {
        let mut unordered = [0; 20];
        unordered[0] = 1;
        write_u32_le(&mut unordered, 4, 2);
        write_u32_le(&mut unordered, 8, 80);
        write_u32_le(&mut unordered, 12, 1);
        write_u32_le(&mut unordered, 16, 60);
        assert_eq!(
            FrameTiming::open(&unordered, 5, 40),
            Err(FrameTimingError::FramesOutOfOrder {
                previous: 2,
                next: 1,
            })
        );
    }
}
