use super::{UnitMemoryPlan, UnitPlane, UnitPlanes};

/// 把顺序逻辑字节映射到经校验的物理平面行。
pub(super) struct UnitOutput<'a> {
    memory: UnitMemoryPlan,
    output: &'a mut [u8],
    cursor: RowCursor,
    written: usize,
}

struct RowCursor {
    planes: UnitPlanes,
    plane: Option<UnitPlane>,
    row: u32,
    column: usize,
}
impl RowCursor {
    /// 定位到紧凑样本序列中给定字节位置对应的平面、行与列。
    ///
    /// # 参数
    /// - `memory`: 输出内存规划。
    /// - `position`: 紧凑样本流中的字节偏移。
    ///
    /// # 返回值
    /// 返回指向该位置的游标。
    fn at(memory: UnitMemoryPlan, mut position: usize) -> Self {
        let mut cursor = Self {
            planes: memory.planes(),
            plane: None,
            row: 0,
            column: 0,
        };
        cursor.next_plane();
        while let Some(plane) = cursor.plane {
            let row_len = plane.geometry().minimum_stride().expect("sample row") as usize;
            let len = row_len * plane.geometry().height() as usize;
            if position < len {
                cursor.row = (position / row_len) as u32;
                cursor.column = position % row_len;
                return cursor;
            }
            position -= len;
            cursor.next_plane();
        }
        debug_assert_eq!(position, 0);
        cursor
    }
    /// 前进到下一个非空平面并重置行列游标。
    fn next_plane(&mut self) {
        self.plane = self
            .planes
            .find(|plane| plane.geometry().width() != 0 && plane.geometry().height() != 0);
        self.row = 0;
        self.column = 0;
    }
    /// 返回当前平面当前行剩余可写字节数。
    fn row_remaining(&self) -> usize {
        self.plane
            .expect("remaining decoded plane")
            .geometry()
            .minimum_stride()
            .expect("sample row") as usize
            - self.column
    }
    /// 返回当前游标在输出缓冲区中的绝对字节偏移。
    fn position(&self) -> usize {
        let memory = self.plane.expect("remaining decoded plane").memory();
        memory.data_offset() as usize + self.row as usize * memory.stride() as usize + self.column
    }
    /// 推进游标指定字节数，必要时跨行并进入下一个平面。
    ///
    /// # 参数
    /// - `count`: 推进的字节数。
    fn advance(&mut self, count: usize) {
        let plane = self.plane.expect("remaining decoded plane");
        self.column += count;
        if self.column == plane.geometry().minimum_stride().expect("sample row") as usize {
            self.column = 0;
            self.row += 1;
            if self.row == plane.geometry().height() {
                self.next_plane();
            }
        }
    }
}

impl<'a> UnitOutput<'a> {
    /// 清零输出缓冲区并初始化指向开头的游标。
    ///
    /// # 参数
    /// - `memory`: 输出内存规划。
    /// - `output`: 待写入的输出缓冲区。
    pub(super) fn new(memory: UnitMemoryPlan, output: &'a mut [u8]) -> Self {
        output.fill(0);
        Self {
            memory,
            output,
            cursor: RowCursor::at(memory, 0),
            written: 0,
        }
    }
    /// 增加已写字节计数并推进游标。
    ///
    /// # 参数
    /// - `count`: 推进的字节数。
    fn advance(&mut self, count: usize) {
        self.written += count;
        self.cursor.advance(count);
    }
    /// 把字节序列写入当前逻辑位置，自动跨行与跨平面。
    ///
    /// # 参数
    /// - `bytes`: 要写入的样本字节。
    pub(super) fn write(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let count = self.cursor.row_remaining().min(bytes.len());
            let start = self.cursor.position();
            self.output[start..start + count].copy_from_slice(&bytes[..count]);
            self.advance(count);
            bytes = &bytes[count..];
        }
    }
    /// 重复写入同一组字节 `repeat` 次，自动跨行与跨平面。
    ///
    /// # 参数
    /// - `bytes`: 要重复的样本字节。
    /// - `repeat`: 重复次数。
    pub(super) fn repeat(&mut self, bytes: &[u8], mut repeat: usize) {
        while repeat > 0 {
            let count = repeat.min(self.cursor.row_remaining() / bytes.len());
            if count == 0 {
                self.write(bytes);
                repeat -= 1;
            } else {
                let start = self.cursor.position();
                let length = count * bytes.len();
                let target = &mut self.output[start..start + length];
                if bytes.len() == 1 {
                    target.fill(bytes[0]);
                } else {
                    for target in target.chunks_exact_mut(bytes.len()) {
                        target.copy_from_slice(bytes);
                    }
                }
                self.advance(length);
                repeat -= count;
            }
        }
    }
    /// 复制距离 `distance` 字节之前、长度为 `len` 的已写入数据（LZ77 匹配）。
    ///
    /// # 参数
    /// - `distance`: 回溯距离，必须不超过已写字节数。
    /// - `len`: 要复制的字节长度。
    pub(super) fn copy_match(&mut self, distance: u16, mut len: usize) {
        let distance = usize::from(distance);
        let mut source = RowCursor::at(self.memory, self.written - distance);
        if distance <= 4 {
            let mut period = [0; 4];
            for byte in &mut period[..distance] {
                *byte = self.output[source.position()];
                source.advance(1);
            }
            self.repeat(&period[..distance], len / distance);
            self.write(&period[..len % distance]);
        } else {
            while len > 0 {
                let count = len
                    .min(distance)
                    .min(source.row_remaining())
                    .min(self.cursor.row_remaining());
                let start = source.position();
                self.output
                    .copy_within(start..start + count, self.cursor.position());
                source.advance(count);
                self.advance(count);
                len -= count;
            }
        }
    }
    /// 结束写入并规范化每个平面行的尾部填充位。
    pub(super) fn finish(self) {
        debug_assert!(self.cursor.plane.is_none());
        debug_assert_eq!(self.written, self.memory.sample_byte_len());
        for plane in self.memory.planes() {
            let geometry = plane.geometry();
            let mask = geometry.row_tail_mask();
            if mask == 0xff {
                continue;
            }
            let row_len = geometry.minimum_stride().expect("sample row") as usize;
            let memory = plane.memory();
            for row in 0..geometry.height() {
                let last = memory.data_offset() as usize
                    + row as usize * memory.stride() as usize
                    + row_len
                    - 1;
                self.output[last] &= mask;
            }
        }
    }

    /// 将紧凑的选中平面字节原地展开到规划好的行中。
    ///
    /// 因为规划步长与平面间偏移只会增加填充，目标位置不会早于其紧凑源位置。
    /// 因此反向遍历可以在执行重叠搬移时保留每个尚未读取的源字节。
    /// 放置完成后，所有物理间隙都会被清零。
    pub(super) fn expand_tight(memory: UnitMemoryPlan, output: &mut [u8]) {
        debug_assert!(output.len() >= memory.byte_len() as usize);
        let mut source_end = memory.sample_byte_len();
        for plane in memory.planes().rev() {
            let geometry = plane.geometry();
            let row_len = geometry.minimum_stride().expect("sample row") as usize;
            let plane_len = row_len * geometry.height() as usize;
            let source_start = source_end - plane_len;
            let target = plane.memory();
            for row in (0..geometry.height() as usize).rev() {
                let source = source_start + row * row_len;
                let destination = target.data_offset() as usize + row * target.stride() as usize;
                output.copy_within(source..source + row_len, destination);
            }
            source_end = source_start;
        }
        debug_assert_eq!(source_end, 0);

        let mut clear_from = 0;
        for plane in memory.planes() {
            let geometry = plane.geometry();
            let row_len = geometry.minimum_stride().expect("sample row") as usize;
            let target = plane.memory();
            for row in 0..geometry.height() as usize {
                let row_start = target.data_offset() as usize + row * target.stride() as usize;
                output[clear_from..row_start].fill(0);
                clear_from = row_start + row_len;
            }
        }
        output[clear_from..memory.byte_len() as usize].fill(0);
    }
}
