//! 把 `FramebufSurface` 包成带输入队列的模拟器后端。

use std::collections::VecDeque;

use ecsui::core::cache::InspectCaches;
use ecsui::render::RenderError;
use ecsui::render::texture::{ColorFormat, Texture};
use ecsui::surface::framebuf::FramebufSurface;
use ecsui::surface::{DisplayInfo, FramebufferAccess, InputEvent, Surface};
use ecsui::types::{Fixed, PhysicalRect};

fn discard(_: &[u8], _: PhysicalRect) {}

/// 宿主模拟器后端：像素留在自己的缓冲区里由窗口读走，输入事件由窗口推入。
pub struct SimSurface {
    framebuffer: FramebufSurface<fn(&[u8], PhysicalRect)>,
    events: VecDeque<InputEvent>,
}

impl SimSurface {
    /// `physical` 是帧缓冲的真实像素尺寸，`scale` 是物理/逻辑像素比。
    pub fn new(physical: (u16, u16), scale: Fixed) -> Self {
        let flush: fn(&[u8], PhysicalRect) = discard;
        Self {
            framebuffer: FramebufSurface::with_scale_and_format(
                physical.0,
                physical.1,
                scale,
                ColorFormat::RGBA8888,
                flush,
            ),
            events: VecDeque::new(),
        }
    }

    /// 推一条输入事件，下一帧由 `App` 取走。
    pub fn push(&mut self, event: impl Into<InputEvent>) {
        self.events.push_back(event.into());
    }
}

impl InspectCaches for SimSurface {}

impl Surface for SimSurface {
    fn display_info(&self) -> DisplayInfo {
        self.framebuffer.display_info()
    }

    fn physical_size(&self) -> (u32, u32) {
        self.framebuffer.physical_size()
    }

    fn flush(&mut self, area: PhysicalRect) -> Result<(), RenderError> {
        self.framebuffer.flush(area)
    }

    fn poll_event(&mut self) -> Option<InputEvent> {
        self.events.pop_front()
    }
}

impl FramebufferAccess for SimSurface {
    fn framebuffer(&mut self) -> Texture<'_> {
        self.framebuffer.framebuffer()
    }
}
