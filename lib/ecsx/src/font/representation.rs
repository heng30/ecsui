type RepresentationIdentity = (u8, u16, u16, u16, u16, u16);
type SelectionRank = (u16, u8, u16, u32, RepresentationIdentity);

/// 单个字面的一种表现所携带的光栅语义。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum FontRepresentationKind {
    /// 固定尺寸的灰度覆盖率采样。
    Coverage { bits: u8 },
    /// 按声明的扩散范围生成的可缩放有符号距离采样。
    SignedDistance { bits: u8, spread: u16 },
    /// 由应用自定义的字形采样语义。
    Application(u16),
}

/// 构造或校验字体表现时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontRepresentationError {
    InvalidBits {
        kind: FontRepresentationKind,
        bits: u8,
    },
    InvalidSpread,
    InvalidDesignPpem,
    InvalidSizeRange {
        min_ppem: u16,
        max_ppem: u16,
    },
    DesignOutsideSizeRange {
        design_ppem: u16,
        min_ppem: u16,
        max_ppem: u16,
    },
    CoverageMustBeFixedSize {
        design_ppem: u16,
        min_ppem: u16,
        max_ppem: u16,
    },
}

/// 字面一种光栅表现的字号与采样契约。
///
/// `decoded_bytes` 仅参与重叠表现之间确定性的选择。
/// 它描述解码后的字形表面组，而不是本条元数据记录的大小。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FontRepresentation {
    kind: FontRepresentationKind,
    design_ppem: u16,
    min_ppem: u16,
    max_ppem: u16,
    decoded_bytes: u32,
}

impl FontRepresentation {
    /// 创建固定尺寸的灰度覆盖率表现。
    pub const fn coverage(
        bits: u8,
        ppem: u16,
        decoded_bytes: u32,
    ) -> Result<Self, FontRepresentationError> {
        Self::new(
            FontRepresentationKind::Coverage { bits },
            ppem,
            ppem,
            ppem,
            decoded_bytes,
        )
    }

    /// 创建带闭区间字号范围的有符号距离表现。
    pub const fn signed_distance(
        bits: u8,
        spread: u16,
        design_ppem: u16,
        min_ppem: u16,
        max_ppem: u16,
        decoded_bytes: u32,
    ) -> Result<Self, FontRepresentationError> {
        Self::new(
            FontRepresentationKind::SignedDistance { bits, spread },
            design_ppem,
            min_ppem,
            max_ppem,
            decoded_bytes,
        )
    }

    /// 创建应用自定义表现。
    pub const fn application(
        kind: u16,
        design_ppem: u16,
        min_ppem: u16,
        max_ppem: u16,
        decoded_bytes: u32,
    ) -> Result<Self, FontRepresentationError> {
        Self::new(
            FontRepresentationKind::Application(kind),
            design_ppem,
            min_ppem,
            max_ppem,
            decoded_bytes,
        )
    }

    /// 构造并校验一条表现契约。
    pub const fn new(
        kind: FontRepresentationKind,
        design_ppem: u16,
        min_ppem: u16,
        max_ppem: u16,
        decoded_bytes: u32,
    ) -> Result<Self, FontRepresentationError> {
        let representation = Self {
            kind,
            design_ppem,
            min_ppem,
            max_ppem,
            decoded_bytes,
        };
        match representation.validate() {
            Ok(()) => Ok(representation),
            Err(error) => Err(error),
        }
    }

    /// 校验与类型相关的字号与采样不变式。
    pub const fn validate(self) -> Result<(), FontRepresentationError> {
        match self.kind {
            FontRepresentationKind::Coverage { bits } => {
                if !matches!(bits, 1 | 2 | 4 | 8) {
                    return Err(FontRepresentationError::InvalidBits {
                        kind: self.kind,
                        bits,
                    });
                }
            }
            FontRepresentationKind::SignedDistance { bits, spread } => {
                if !matches!(bits, 4 | 8) {
                    return Err(FontRepresentationError::InvalidBits {
                        kind: self.kind,
                        bits,
                    });
                }
                if spread == 0 {
                    return Err(FontRepresentationError::InvalidSpread);
                }
            }
            FontRepresentationKind::Application(_) => {}
        }

        if self.design_ppem == 0 {
            return Err(FontRepresentationError::InvalidDesignPpem);
        }
        if self.min_ppem == 0 || self.min_ppem > self.max_ppem {
            return Err(FontRepresentationError::InvalidSizeRange {
                min_ppem: self.min_ppem,
                max_ppem: self.max_ppem,
            });
        }
        if self.design_ppem < self.min_ppem || self.design_ppem > self.max_ppem {
            return Err(FontRepresentationError::DesignOutsideSizeRange {
                design_ppem: self.design_ppem,
                min_ppem: self.min_ppem,
                max_ppem: self.max_ppem,
            });
        }
        if matches!(self.kind, FontRepresentationKind::Coverage { .. })
            && (self.min_ppem != self.design_ppem || self.max_ppem != self.design_ppem)
        {
            return Err(FontRepresentationError::CoverageMustBeFixedSize {
                design_ppem: self.design_ppem,
                min_ppem: self.min_ppem,
                max_ppem: self.max_ppem,
            });
        }
        Ok(())
    }

    /// 返回该表现的光栅语义类别。
    pub const fn kind(self) -> FontRepresentationKind {
        self.kind
    }

    /// 返回设计字号（以 ppem 计）。
    pub const fn design_ppem(self) -> u16 {
        self.design_ppem
    }

    /// 返回支持的最小字号（含边界，单位 ppem）。
    pub const fn min_ppem(self) -> u16 {
        self.min_ppem
    }

    /// 返回支持的最大字号（含边界，单位 ppem）。
    pub const fn max_ppem(self) -> u16 {
        self.max_ppem
    }

    /// 返回解码后字形表面的字节数。
    pub const fn decoded_bytes(self) -> u32 {
        self.decoded_bytes
    }

    /// 判断该表现是否支持给定的 ppem 字号。
    pub const fn supports(self, ppem: u16) -> bool {
        ppem >= self.min_ppem && ppem <= self.max_ppem
    }

    /// 返回用于去重与确定性排序的选择身份元组。
    const fn selection_identity(self) -> RepresentationIdentity {
        let (class, detail, spread) = match self.kind {
            FontRepresentationKind::Coverage { bits } => (0, bits as u16, 0),
            FontRepresentationKind::SignedDistance { bits, spread } => (1, bits as u16, spread),
            FontRepresentationKind::Application(kind) => (2, kind, 0),
        };
        (
            class,
            detail,
            spread,
            self.design_ppem,
            self.min_ppem,
            self.max_ppem,
        )
    }

    /// 返回给定字号与设计字号之差的绝对值。
    fn distance_to_design(self, ppem: u16) -> u16 {
        self.design_ppem.abs_diff(ppem)
    }

    /// 返回给定字号到支持范围的距离：范围内为 0，否则为到最近边界的距离。
    fn distance_to_range(self, ppem: u16) -> u16 {
        if ppem < self.min_ppem {
            self.min_ppem - ppem
        } else {
            ppem.saturating_sub(self.max_ppem)
        }
    }
}

/// 一次字号请求所考虑的表现类型。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontRepresentationPreference {
    #[default]
    Auto,
    Coverage,
    SignedDistance,
    Application(u16),
}

/// 没有表现覆盖请求字号时的行为。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontRepresentationFallback {
    #[default]
    Reject,
    Nearest,
}

/// 单个请求字号的选择策略。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontRepresentationRequest {
    ppem: u16,
    preference: FontRepresentationPreference,
    fallback: FontRepresentationFallback,
}

impl FontRepresentationRequest {
    /// 创建指定字号的请求，默认使用 `Auto` 偏好与 `Reject` 回退策略。
    pub const fn new(ppem: u16) -> Self {
        Self {
            ppem,
            preference: FontRepresentationPreference::Auto,
            fallback: FontRepresentationFallback::Reject,
        }
    }

    /// 替换表现类型偏好。
    pub const fn with_preference(mut self, preference: FontRepresentationPreference) -> Self {
        self.preference = preference;
        self
    }

    /// 替换无匹配时的回退策略。
    pub const fn with_fallback(mut self, fallback: FontRepresentationFallback) -> Self {
        self.fallback = fallback;
        self
    }

    /// 返回请求的字号（ppem）。
    pub const fn ppem(self) -> u16 {
        self.ppem
    }

    /// 返回表现类型偏好。
    pub const fn preference(self) -> FontRepresentationPreference {
        self.preference
    }

    /// 返回无匹配时的回退策略。
    pub const fn fallback(self) -> FontRepresentationFallback {
        self.fallback
    }
}

/// 校验表现集合或从中选择时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontSelectionError {
    Empty,
    InvalidRequestSize,
    InvalidRepresentation {
        index: usize,
        error: FontRepresentationError,
    },
    DuplicateRepresentation {
        first: usize,
        duplicate: usize,
    },
    NoMatch,
}

/// 确定性选择的结果，不依赖记录存储的生命周期。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontRepresentationMatch {
    index: usize,
    representation: FontRepresentation,
    used_fallback: bool,
}

impl FontRepresentationMatch {
    /// 返回选中记录在集合中的索引。
    pub const fn index(self) -> usize {
        self.index
    }

    /// 返回选中的表现。
    pub const fn representation(self) -> FontRepresentation {
        self.representation
    }

    /// 返回本次选择是否使用了回退策略。
    pub const fn used_fallback(self) -> bool {
        self.used_fallback
    }
}

/// 字体字面表现集合的经校验、无分配视图。
#[derive(Clone, Copy, Debug)]
pub struct FontRepresentations<'a> {
    records: &'a [FontRepresentation],
}

impl<'a> FontRepresentations<'a> {
    /// 校验表现记录切片并构造无分配的表现集合视图。
    ///
    /// # 参数
    /// - `records`: 表现记录切片，至少包含一条且不能有重复选择身份
    ///
    /// # 错误
    /// 记录为空、任一条表现校验失败或存在重复选择身份时返回对应的 `FontSelectionError`。
    pub fn new(records: &'a [FontRepresentation]) -> Result<Self, FontSelectionError> {
        Self::validate_by(records.len(), |index| records[index])?;
        Ok(Self { records })
    }

    /// 通过按索引取值的访问器校验给定数量的表现记录，避免额外分配。
    ///
    /// # 参数
    /// - `count`: 需要校验的记录条数
    /// - `record`: 按索引返回第 `index` 条表现的访问器
    ///
    /// # 错误
    /// `count` 为 0 时返回 `Empty`；任一记录校验失败返回 `InvalidRepresentation`；出现重复选择身份返回 `DuplicateRepresentation`。
    pub(crate) fn validate_by(
        count: usize,
        record: impl Fn(usize) -> FontRepresentation,
    ) -> Result<(), FontSelectionError> {
        if count == 0 {
            return Err(FontSelectionError::Empty);
        }
        for index in 0..count {
            let representation = record(index);
            representation
                .validate()
                .map_err(|error| FontSelectionError::InvalidRepresentation { index, error })?;
            for first in 0..index {
                let earlier = record(first);
                if earlier.selection_identity() == representation.selection_identity() {
                    return Err(FontSelectionError::DuplicateRepresentation {
                        first,
                        duplicate: index,
                    });
                }
            }
        }
        Ok(())
    }

    /// 返回底层表现记录切片。
    pub const fn as_slice(self) -> &'a [FontRepresentation] {
        self.records
    }

    /// 返回表现记录条数。
    pub const fn len(self) -> usize {
        self.records.len()
    }

    /// 判断表现集合是否为空。
    pub const fn is_empty(self) -> bool {
        self.records.is_empty()
    }

    /// 按请求策略选择最匹配的一条表现。
    ///
    /// # 参数
    /// - `request`: 目标字号、类型偏好与回退策略
    ///
    /// # 返回值
    /// 返回命中记录索引、表现及是否使用回退的匹配结果。
    ///
    /// # 错误
    /// 请求字号为 0 返回 `InvalidRequestSize`；没有可接受的表现时返回 `NoMatch`。
    pub fn select(
        self,
        request: FontRepresentationRequest,
    ) -> Result<FontRepresentationMatch, FontSelectionError> {
        request.select_by(self.len(), |index| self.records[index])
    }
}

impl FontRepresentationRequest {
    /// 通过按索引取值的访问器在给定数量的记录中选择最匹配的表现。
    ///
    /// # 参数
    /// - `count`: 参与选择的记录条数
    /// - `record`: 按索引返回第 `index` 条表现的访问器
    ///
    /// # 返回值
    /// 返回命中记录索引、表现及是否使用回退的匹配结果。
    ///
    /// # 错误
    /// 请求字号为 0 返回 `InvalidRequestSize`；没有可接受的表现时返回 `NoMatch`。
    pub(crate) fn select_by(
        self,
        count: usize,
        record: impl Fn(usize) -> FontRepresentation,
    ) -> Result<FontRepresentationMatch, FontSelectionError> {
        if self.ppem == 0 {
            return Err(FontSelectionError::InvalidRequestSize);
        }

        let covered = self.best_match_by(count, &record, false);
        if let Some((index, representation)) = covered {
            return Ok(FontRepresentationMatch {
                index,
                representation,
                used_fallback: false,
            });
        }
        if self.fallback == FontRepresentationFallback::Nearest
            && let Some((index, representation)) = self.best_match_by(count, &record, true)
        {
            return Ok(FontRepresentationMatch {
                index,
                representation,
                used_fallback: true,
            });
        }
        Err(FontSelectionError::NoMatch)
    }

    /// 在给定记录中找出策略可接受且排序键最小的表现。
    ///
    /// # 参数
    /// - `count`: 参与比较的记录条数
    /// - `record`: 按索引返回表现的访问器
    /// - `allow_outside_range`: 是否放宽字号范围限制，用于回退候选
    ///
    /// # 返回值
    /// 找到时返回索引与表现，否则返回 `None`。
    fn best_match_by(
        self,
        count: usize,
        record: &impl Fn(usize) -> FontRepresentation,
        allow_outside_range: bool,
    ) -> Option<(usize, FontRepresentation)> {
        (0..count)
            .map(|index| (index, record(index)))
            .filter(|(_, representation)| self.accepts(*representation, allow_outside_range))
            .filter(|(_, representation)| allow_outside_range || representation.supports(self.ppem))
            .min_by_key(|(_, representation)| self.rank(*representation, allow_outside_range))
    }
}

impl FontRepresentationRequest {
    /// 判断一条表现是否满足当前类型偏好。
    ///
    /// # 参数
    /// - `representation`: 待检查的表现
    /// - `allow_outside_range`: 回退模式下是否放宽 `Auto` 对覆盖率表现精确设计字号的限制
    ///
    /// # 返回值
    /// 符合偏好时返回 `true`。
    fn accepts(self, representation: FontRepresentation, allow_outside_range: bool) -> bool {
        match (self.preference, representation.kind) {
            (FontRepresentationPreference::Auto, FontRepresentationKind::Coverage { .. }) => {
                allow_outside_range || representation.design_ppem == self.ppem
            }
            (FontRepresentationPreference::Auto, FontRepresentationKind::SignedDistance { .. }) => {
                true
            }
            (FontRepresentationPreference::Auto, FontRepresentationKind::Application(_)) => false,
            (FontRepresentationPreference::Coverage, FontRepresentationKind::Coverage { .. }) => {
                true
            }
            (
                FontRepresentationPreference::SignedDistance,
                FontRepresentationKind::SignedDistance { .. },
            ) => true,
            (
                FontRepresentationPreference::Application(expected),
                FontRepresentationKind::Application(actual),
            ) => expected == actual,
            _ => false,
        }
    }

    /// 计算表现的选择排序键：依次比较范围距离、类型优先、设计距离、解码开销与选择身份。
    fn rank(self, representation: FontRepresentation, outside_range: bool) -> SelectionRank {
        (
            if outside_range {
                representation.distance_to_range(self.ppem)
            } else {
                0
            },
            if !outside_range
                && self.preference == FontRepresentationPreference::Auto
                && matches!(
                    representation.kind,
                    FontRepresentationKind::SignedDistance { .. }
                )
            {
                1
            } else {
                0
            },
            representation.distance_to_design(self.ppem),
            representation.decoded_bytes,
            representation.selection_identity(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证选中结果不依赖表现记录存储的生命周期，记录释放后仍可读取。
    #[test]
    fn selected_metadata_outlives_native_storage() {
        let selected = {
            let records = [FontRepresentation::coverage(4, 16, 512).unwrap()];
            FontRepresentations::new(&records)
                .unwrap()
                .select(FontRepresentationRequest::new(16))
                .unwrap()
        };
        assert_eq!(selected.index(), 0);
        assert_eq!(
            selected.representation(),
            FontRepresentation::coverage(4, 16, 512).unwrap()
        );
        assert!(!selected.used_fallback());
    }

    /// 验证基于访问器的选择与切片选择结果一致，且访问次数不超过记录条数的两倍。
    #[test]
    fn record_access_selection_has_two_pass_bound_and_identical_policy() {
        use core::cell::Cell;
        let records = [
            FontRepresentation::coverage(4, 16, 512).unwrap(),
            FontRepresentation::signed_distance(8, 4, 24, 17, 48, 1024).unwrap(),
            FontRepresentation::signed_distance(8, 8, 64, 49, 128, 2048).unwrap(),
            FontRepresentation::application(42, 32, 1, 128, 512).unwrap(),
        ];
        let native = FontRepresentations::new(&records).unwrap();
        for size in [0, 1, 16, 17, 24, 48, 49, 64, 128, 129, u16::MAX] {
            for preference in [
                FontRepresentationPreference::Auto,
                FontRepresentationPreference::Coverage,
                FontRepresentationPreference::SignedDistance,
                FontRepresentationPreference::Application(42),
            ] {
                for fallback in [
                    FontRepresentationFallback::Reject,
                    FontRepresentationFallback::Nearest,
                ] {
                    let request = FontRepresentationRequest::new(size)
                        .with_preference(preference)
                        .with_fallback(fallback);
                    let calls = Cell::new(0);
                    let selected = request.select_by(records.len(), |index| {
                        calls.set(calls.get() + 1);
                        let value = records[index];
                        FontRepresentation::new(
                            value.kind(),
                            value.design_ppem(),
                            value.min_ppem(),
                            value.max_ppem(),
                            value.decoded_bytes(),
                        )
                        .unwrap()
                    });
                    assert_eq!(selected, native.select(request));
                    assert!(calls.get() <= records.len() * 2);
                    if size == 0 {
                        assert_eq!(calls.get(), 0);
                    }
                }
            }
        }
    }

    /// 构造覆盖率表现，校验失败时 panic。
    ///
    /// # 参数
    /// - `bits`: 每采样位深
    /// - `ppem`: 覆盖率表现的固定字号
    /// - `bytes`: 解码后的字节数
    ///
    /// # 返回值
    /// 校验通过的覆盖率表现。
    fn coverage(bits: u8, ppem: u16, bytes: u32) -> FontRepresentation {
        FontRepresentation::coverage(bits, ppem, bytes).unwrap()
    }

    /// 构造有符号距离表现，校验失败时 panic。
    ///
    /// # 参数
    /// - `bits`: 每采样位深
    /// - `spread`: 声明扩散范围
    /// - `design`: 设计字号（ppem）
    /// - `min`: 支持的最小字号（含边界）
    /// - `max`: 支持的最大字号（含边界）
    /// - `bytes`: 解码后的字节数
    ///
    /// # 返回值
    /// 校验通过的 SDF 表现。
    fn sdf(
        bits: u8,
        spread: u16,
        design: u16,
        min: u16,
        max: u16,
        bytes: u32,
    ) -> FontRepresentation {
        FontRepresentation::signed_distance(bits, spread, design, min, max, bytes).unwrap()
    }

    /// 验证构造函数会拒绝非法位深、零扩散范围、设计字号越界与非固定尺寸的覆盖率表现。
    #[test]
    fn constructors_enforce_kind_specific_contracts() {
        assert_eq!(
            FontRepresentation::coverage(3, 12, 64),
            Err(FontRepresentationError::InvalidBits {
                kind: FontRepresentationKind::Coverage { bits: 3 },
                bits: 3,
            })
        );
        assert_eq!(
            FontRepresentation::signed_distance(8, 0, 24, 17, 48, 256),
            Err(FontRepresentationError::InvalidSpread)
        );
        assert_eq!(
            FontRepresentation::signed_distance(8, 4, 16, 17, 48, 256),
            Err(FontRepresentationError::DesignOutsideSizeRange {
                design_ppem: 16,
                min_ppem: 17,
                max_ppem: 48,
            })
        );
        assert_eq!(
            FontRepresentation::new(FontRepresentationKind::Coverage { bits: 4 }, 16, 12, 16, 64,),
            Err(FontRepresentationError::CoverageMustBeFixedSize {
                design_ppem: 16,
                min_ppem: 12,
                max_ppem: 16,
            })
        );
    }

    /// 验证 `Auto` 偏好优先选精确字号的覆盖率表现，再按 SDF 范围选最近的匹配。
    #[test]
    fn auto_uses_exact_coverage_then_sdf_ranges() {
        let records = [
            coverage(4, 12, 144),
            coverage(4, 16, 256),
            sdf(8, 4, 24, 17, 48, 576),
            sdf(8, 8, 64, 49, 128, 4096),
        ];
        let representations = FontRepresentations::new(&records).unwrap();

        assert_eq!(
            representations
                .select(FontRepresentationRequest::new(16))
                .unwrap()
                .index(),
            1
        );
        assert_eq!(
            representations
                .select(FontRepresentationRequest::new(40))
                .unwrap()
                .index(),
            2
        );
        assert_eq!(
            representations
                .select(FontRepresentationRequest::new(72))
                .unwrap()
                .index(),
            3
        );
    }

    /// 验证 `Auto` 下精确字号的覆盖率表现优先于设计字号相同的 SDF。
    #[test]
    fn auto_exact_coverage_precedes_an_exact_sdf_design_size() {
        let exact_sdf = sdf(4, 4, 16, 12, 32, 64);
        let exact_coverage = coverage(8, 16, 256);
        let records = [exact_sdf, exact_coverage];
        let selected = FontRepresentations::new(&records)
            .unwrap()
            .select(FontRepresentationRequest::new(16))
            .unwrap();
        assert_eq!(selected.representation(), exact_coverage);
    }

    /// 验证选择结果与记录排列顺序无关。
    #[test]
    fn selection_is_independent_of_record_order() {
        let a = sdf(8, 4, 24, 17, 64, 900);
        let b = sdf(8, 4, 48, 32, 96, 500);
        let first = [a, b];
        let second = [b, a];
        let request = FontRepresentationRequest::new(40);

        let selected_a = FontRepresentations::new(&first)
            .unwrap()
            .select(request)
            .unwrap()
            .representation();
        let selected_b = FontRepresentations::new(&second)
            .unwrap()
            .select(request)
            .unwrap()
            .representation();
        assert_eq!(selected_a, selected_b);
        assert_eq!(selected_a, b);
    }

    /// 验证重叠范围在相同设计距离下优先选择解码开销更小的表现。
    #[test]
    fn overlapping_ranges_use_cost_after_design_distance() {
        let expensive = sdf(8, 4, 24, 17, 48, 900);
        let compact = sdf(4, 4, 24, 17, 48, 400);
        let records = [expensive, compact];
        let selected = FontRepresentations::new(&records)
            .unwrap()
            .select(FontRepresentationRequest::new(30))
            .unwrap();
        assert_eq!(selected.representation(), compact);
    }

    /// 验证显式指定的类型不会匹配到其它类型，仅在开启回退时按最近选择。
    #[test]
    fn explicit_kind_never_crosses_to_another_kind() {
        let records = [coverage(4, 16, 256), sdf(8, 4, 24, 17, 48, 576)];
        let representations = FontRepresentations::new(&records).unwrap();
        let coverage_request = FontRepresentationRequest::new(24)
            .with_preference(FontRepresentationPreference::Coverage);
        assert_eq!(
            representations.select(coverage_request),
            Err(FontSelectionError::NoMatch)
        );
        let nearest = coverage_request.with_fallback(FontRepresentationFallback::Nearest);
        let selected = representations.select(nearest).unwrap();
        assert_eq!(selected.index(), 0);
        assert!(selected.used_fallback());
    }

    /// 验证 `Auto` 在无覆盖时默认拒绝，开启最近回退后会标记使用了回退。
    #[test]
    fn auto_rejects_or_marks_out_of_contract_fallback() {
        let records = [sdf(8, 4, 24, 17, 48, 576)];
        let representations = FontRepresentations::new(&records).unwrap();
        assert_eq!(
            representations.select(FontRepresentationRequest::new(96)),
            Err(FontSelectionError::NoMatch)
        );

        let selected = representations
            .select(
                FontRepresentationRequest::new(96)
                    .with_fallback(FontRepresentationFallback::Nearest),
            )
            .unwrap();
        assert_eq!(selected.index(), 0);
        assert!(selected.used_fallback());
    }

    /// 验证 `Auto` 的最近回退可以落到固定尺寸的覆盖率表现上。
    #[test]
    fn auto_nearest_can_fall_back_to_a_fixed_coverage_size() {
        let records = [coverage(4, 12, 144), coverage(4, 16, 256)];
        let selected = FontRepresentations::new(&records)
            .unwrap()
            .select(
                FontRepresentationRequest::new(15)
                    .with_fallback(FontRepresentationFallback::Nearest),
            )
            .unwrap();
        assert_eq!(selected.index(), 1);
        assert!(selected.used_fallback());
    }

    /// 验证表现集合拒绝选择身份重复的记录。
    #[test]
    fn collection_rejects_duplicate_selection_contracts() {
        let records = [sdf(8, 4, 24, 17, 48, 576), sdf(8, 4, 24, 17, 48, 512)];
        assert!(matches!(
            FontRepresentations::new(&records),
            Err(FontSelectionError::DuplicateRepresentation {
                first: 0,
                duplicate: 1,
            })
        ));
    }

    /// 验证请求字号为 0 时选择返回 `InvalidRequestSize`。
    #[test]
    fn zero_request_is_rejected() {
        let records = [coverage(4, 16, 256)];
        assert_eq!(
            FontRepresentations::new(&records)
                .unwrap()
                .select(FontRepresentationRequest::new(0)),
            Err(FontSelectionError::InvalidRequestSize)
        );
    }
}
