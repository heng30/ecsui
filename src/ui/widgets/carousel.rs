//! Looping card carousel. Cards are ordinary child widgets that draw
//! themselves; the carousel only places, scales, fades and animates them.
//!
//! Card children should be absolutely positioned and fill the carousel's
//! rect (`position: Absolute`, `left/top: 0`, `width/height: 100%`).

use alloc::vec::Vec;

use crate::anim::{MotionPolicy, Tween};
use crate::ecs::{CommandError, Component, DeltaTimeMs, Entity, World};
use crate::input::event::contract::Event;
use crate::input::event::gesture::{DragCancel, DragEnd, DragMove, DragStart, Tap};
use crate::input::event::scroll::TouchAction;
use crate::render::command::DrawCommand;
use crate::types::{Color, Dimension, Fixed, Rect, Transform};
use crate::ui::element::{icon, view as element_view};
use crate::ui::icons::{ICON_CHEVRON_LEFT, ICON_CHEVRON_RIGHT};
use crate::ui::layout::{AlignItems, JustifyContent, Position};
use crate::ui::theme::{ColorToken, ThemedColor};
use crate::ui::widgets::transform::WidgetTransform;
use crate::ui::{Children, ComputedRect, Hidden, OffscreenRender, UiScope};

const ARROW_HIT_WIDTH: i32 = 40;
const FADE_END: Fixed = Fixed::from_ratio(5, 2);

#[crate::component]
#[derive(Clone, Copy)]
pub struct Carousel {
    /// Selected card index.
    pub index: u8,
    /// Continuous position in card slots; updated by the animation system.
    pub offset: Fixed,
    /// Transition duration in milliseconds; 0 applies changes immediately.
    pub duration_ms: u16,
    /// Wrap switching past the first/last card.
    pub looped: bool,
    /// Scale of adjacent cards relative to the focused card.
    pub side_scale: Fixed,
    /// Horizontal spacing of adjacent cards as a fraction of the carousel width.
    pub spacing: Fixed,
    /// Opacity of adjacent cards; 255 disables fading.
    pub side_opacity: u8,
    /// Show built-in previous/next arrow controls.
    pub arrows: bool,
    pub arrow_color: ThemedColor,
    pub arrow_size: Fixed,
    /// Container background; transparent by default.
    pub background_color: ThemedColor,
    /// Enable horizontal swipe switching.
    pub swipe: bool,
    /// Fraction of a card slot that must be dragged before releasing switches.
    pub swipe_threshold: Fixed,
}

impl Default for Carousel {
    fn default() -> Self {
        Self {
            index: 0,
            offset: Fixed::ZERO,
            duration_ms: 180,
            looped: true,
            side_scale: Fixed::from_ratio(4, 5),
            spacing: Fixed::from_ratio(2, 5),
            side_opacity: 255,
            arrows: false,
            arrow_color: ThemedColor::Token(ColorToken::OnSurface),
            arrow_size: Fixed::from_int(18),
            background_color: ThemedColor::Raw(Color::rgba(0, 0, 0, 0)),
            swipe: true,
            swipe_threshold: Fixed::from_ratio(1, 5),
        }
    }
}

impl Carousel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_index(mut self, index: u8) -> Self {
        self.index = index;
        self
    }

    pub fn with_duration_ms(mut self, duration_ms: u16) -> Self {
        self.duration_ms = duration_ms;
        self
    }

    pub fn with_looped(mut self, looped: bool) -> Self {
        self.looped = looped;
        self
    }

    pub fn with_side_scale(mut self, scale: impl Into<Fixed>) -> Self {
        self.side_scale = scale.into();
        self
    }

    pub fn with_spacing(mut self, spacing: impl Into<Fixed>) -> Self {
        self.spacing = spacing.into();
        self
    }

    pub fn with_side_opacity(mut self, opacity: u8) -> Self {
        self.side_opacity = opacity;
        self
    }

    pub fn with_arrows(mut self, arrows: bool) -> Self {
        self.arrows = arrows;
        self
    }

    pub fn with_arrow_color(mut self, color: impl Into<ThemedColor>) -> Self {
        self.arrow_color = color.into();
        self
    }

    pub fn with_arrow_size(mut self, size: impl Into<Fixed>) -> Self {
        self.arrow_size = size.into();
        self
    }

    pub fn with_background_color(mut self, color: impl Into<ThemedColor>) -> Self {
        self.background_color = color.into();
        self
    }

    pub fn with_swipe(mut self, swipe: bool) -> Self {
        self.swipe = swipe;
        self
    }

    pub fn with_swipe_threshold(mut self, threshold: impl Into<Fixed>) -> Self {
        self.swipe_threshold = threshold.into();
        self
    }
}

#[derive(Clone, Copy)]
struct CarouselCard {
    slot: u16,
    managed_offscreen: bool,
}
impl Component for CarouselCard {}

struct CarouselArrow;
impl Component for CarouselArrow {}

#[derive(Clone, Copy)]
struct CarouselDrag {
    original_slot: i32,
    start_offset: Fixed,
    horizontal: Option<bool>,
}

#[derive(Clone, Copy)]
struct CarouselState {
    index: u8,
    tween: Option<Tween>,
    count: u16,
    drag: Option<CarouselDrag>,
}
impl Component for CarouselState {}

/// Advance to the next card, wrapping when `looped` is set.
pub fn next(world: &mut World, entity: Entity) -> bool {
    step(world, entity, 1)
}

/// Move to the previous card, wrapping when `looped` is set.
pub fn prev(world: &mut World, entity: Entity) -> bool {
    step(world, entity, -1)
}

/// Select `target`, animating along the shortest cyclic path when `looped` is set.
pub fn select(world: &mut World, entity: Entity, target: u8) -> bool {
    let count = tag_cards(world, entity);
    if count == 0 {
        return false;
    }
    ensure_state(world, entity);
    let Some(mut carousel) = world.get::<Carousel>(entity).copied() else {
        return false;
    };
    let Some(mut state) = world.get::<CarouselState>(entity).copied() else {
        return false;
    };
    let current = (carousel.index as usize).min(count - 1) as u8;
    let target = if carousel.looped {
        (target as usize % count) as u8
    } else if (target as usize) < count {
        target
    } else {
        return false;
    };
    if target == current || count == 1 {
        return false;
    }
    state.count = count as u16;
    let base = state.tween.map_or(carousel.offset, |tween| tween.to);
    let delta = cyclic_delta(current as i32, target as i32, count, carousel.looped);
    aim(
        world,
        &mut carousel,
        &mut state,
        target,
        base + Fixed::from_int(delta),
    );
    write_back(world, entity, &carousel, &state);
    true
}

fn step(world: &mut World, entity: Entity, direction: i32) -> bool {
    let count = tag_cards(world, entity);
    if count <= 1 {
        return false;
    }
    ensure_state(world, entity);
    let Some(mut carousel) = world.get::<Carousel>(entity).copied() else {
        return false;
    };
    let Some(mut state) = world.get::<CarouselState>(entity).copied() else {
        return false;
    };
    state.count = count as u16;
    let current = (carousel.index as usize).min(count - 1) as i32;
    let target = current + direction;
    let target = if target < 0 || target >= count as i32 {
        if !carousel.looped {
            return false;
        }
        target.rem_euclid(count as i32)
    } else {
        target
    };
    let base = state.tween.map_or(carousel.offset, |tween| tween.to);
    aim(
        world,
        &mut carousel,
        &mut state,
        target as u8,
        base + Fixed::from_int(direction),
    );
    write_back(world, entity, &carousel, &state);
    true
}

fn ensure_state(world: &mut World, entity: Entity) {
    if world.has::<CarouselState>(entity) {
        return;
    }
    let Some(carousel) = world.get::<Carousel>(entity).copied() else {
        return;
    };
    world.insert(
        entity,
        CarouselState {
            index: carousel.index,
            tween: None,
            count: 0,
            drag: None,
        },
    );
    if let Some(slot) = world.get_mut::<Carousel>(entity) {
        slot.offset = Fixed::from_int(slot.index as i32);
    }
}

fn aim(
    world: &World,
    carousel: &mut Carousel,
    state: &mut CarouselState,
    new_index: u8,
    target_offset: Fixed,
) {
    let immediate = carousel.duration_ms == 0
        || world.resource::<MotionPolicy>() == Some(&MotionPolicy::Reduced);
    state.index = new_index;
    state.drag = None;
    carousel.index = new_index;
    if immediate {
        state.tween = None;
        carousel.offset = Fixed::from_int(new_index as i32);
    } else {
        state.tween = Some(Tween::ease_to(
            carousel.offset,
            target_offset,
            carousel.duration_ms,
        ));
    }
}

fn write_back(world: &mut World, entity: Entity, carousel: &Carousel, state: &CarouselState) {
    if let Some(slot) = world.get_mut::<Carousel>(entity) {
        slot.index = carousel.index;
        slot.offset = carousel.offset;
    }
    world.insert(entity, *state);
    world.invalidate_visual(entity);
}

fn cyclic_delta(from: i32, to: i32, count: usize, looped: bool) -> i32 {
    if !looped {
        return to - from;
    }
    let count = count as i32;
    let forward = (to - from).rem_euclid(count);
    let backward = count - forward;
    if forward <= backward {
        forward
    } else {
        -backward
    }
}

fn wrap_distance(slot: usize, offset: Fixed, count: usize, looped: bool) -> Fixed {
    let mut distance = Fixed::from_int(slot as i32) - offset;
    if looped && count > 1 {
        let span = Fixed::from_int(count as i32);
        let half = span / Fixed::from_int(2);
        while distance > half {
            distance -= span;
        }
        while distance <= -half {
            distance += span;
        }
    }
    distance
}

fn card_pose(distance: Fixed, width: Fixed, carousel: &Carousel) -> (Transform, u8) {
    let magnitude = distance.abs();
    let unit = if magnitude >= Fixed::ONE {
        Fixed::ONE
    } else {
        magnitude
    };
    let scale = Fixed::ONE + (carousel.side_scale - Fixed::ONE) * unit;
    let x = distance * carousel.spacing * width;
    let transform = Transform::translate(x, Fixed::ZERO).compose(&Transform::scale(scale, scale));
    if carousel.side_opacity == u8::MAX {
        return (transform, 255);
    }
    let side = Fixed::from_int(carousel.side_opacity as i32) / Fixed::from_int(255);
    let full_until = Fixed::HALF;
    let opacity = if magnitude <= full_until {
        Fixed::ONE
    } else if magnitude <= Fixed::ONE {
        let t = (magnitude - full_until) / (Fixed::ONE - full_until);
        Fixed::ONE - (Fixed::ONE - side) * t
    } else if magnitude < FADE_END {
        side * (FADE_END - magnitude) / (FADE_END - Fixed::ONE)
    } else {
        Fixed::ZERO
    };
    let byte = (opacity * Fixed::from_int(255)).to_int().clamp(0, 255) as u8;
    (transform, byte)
}

fn tag_cards(world: &mut World, entity: Entity) -> usize {
    let len = world.get::<Children>(entity).map_or(0, |c| c.0.len());
    let mut next_slot = 0u16;
    let mut count = 0usize;
    for index in 0..len {
        let Some(child) = world
            .get::<Children>(entity)
            .and_then(|children| children.0.get(index))
            .copied()
        else {
            continue;
        };
        if !world.is_alive(child) || world.has::<CarouselArrow>(child) {
            continue;
        }
        if let Some(card) = world.get::<CarouselCard>(child) {
            next_slot = next_slot.max(card.slot.saturating_add(1));
            count += 1;
        }
    }
    for index in 0..len {
        let Some(child) = world
            .get::<Children>(entity)
            .and_then(|children| children.0.get(index))
            .copied()
        else {
            continue;
        };
        if !world.is_alive(child)
            || world.has::<CarouselArrow>(child)
            || world.has::<CarouselCard>(child)
        {
            continue;
        }
        world.insert(
            child,
            CarouselCard {
                slot: next_slot,
                managed_offscreen: false,
            },
        );
        next_slot = next_slot.saturating_add(1);
        count += 1;
    }
    count
}

fn card_bounds(world: &World, child: Entity) -> Option<Rect> {
    let (rect, affine, projective) = crate::ui::geometry::widget_render_geometry(world, child)?;
    crate::ui::geometry::transformed_clip_bounds(rect, affine, projective)
}

fn apply_card_pose(
    world: &mut World,
    child: Entity,
    transform: Transform,
    opacity: u8,
    fade: bool,
    sync_hit_test: bool,
) -> bool {
    let managed = world
        .get::<CarouselCard>(child)
        .is_some_and(|card| card.managed_offscreen);
    if !fade {
        if managed {
            world.remove::<OffscreenRender>(child);
            if let Some(card) = world.get_mut::<CarouselCard>(child) {
                card.managed_offscreen = false;
            }
            world.invalidate_visual(child);
        }
        let existing = world.get::<WidgetTransform>(child).map(|value| value.0);
        if existing == Some(transform) || (existing.is_none() && transform.is_identity()) {
            return false;
        }
        if let Some(target) = world.get_mut::<WidgetTransform>(child) {
            target.0 = transform;
        } else {
            world.insert(child, WidgetTransform(transform));
        }
        world.invalidate_transform(child);
        if sync_hit_test {
            crate::input::event::hit_test::invalidate_hit_test_geometry(world);
        }
        return true;
    }

    let cached = managed || world.has::<OffscreenRender>(child);
    let old_bounds = cached.then(|| card_bounds(world, child)).flatten();
    let existing = world.get::<WidgetTransform>(child).map(|value| value.0);
    let transform_changed =
        existing != Some(transform) && !(existing.is_none() && transform.is_identity());
    if transform_changed {
        if let Some(target) = world.get_mut::<WidgetTransform>(child) {
            target.0 = transform;
        } else {
            world.insert(child, WidgetTransform(transform));
        }
    }
    let (opacity_changed, inserted) = if world.has::<OffscreenRender>(child) {
        let changed = world
            .get_mut::<OffscreenRender>(child)
            .is_some_and(|offscreen| {
                if offscreen.opacity == opacity {
                    false
                } else {
                    offscreen.opacity = opacity;
                    true
                }
            });
        (changed, false)
    } else {
        world.insert(child, OffscreenRender::new().with_opacity(opacity));
        if let Some(card) = world.get_mut::<CarouselCard>(child) {
            card.managed_offscreen = true;
        }
        (true, true)
    };
    if inserted {
        world.invalidate_visual(child);
        return true;
    }
    if !transform_changed && !opacity_changed {
        return false;
    }
    if cached {
        let new_bounds = card_bounds(world, child);
        match (old_bounds, new_bounds) {
            (Some(old), Some(new)) => {
                world.invalidate_rect(old.union(&new).inflate(Fixed::ONE));
            }
            (Some(old), None) => {
                world.invalidate_rect(old.inflate(Fixed::ONE));
            }
            (None, Some(new)) => {
                world.invalidate_rect(new.inflate(Fixed::ONE));
            }
            (None, None) => world.invalidate_visual(child),
        }
        if transform_changed && sync_hit_test {
            crate::input::event::hit_test::invalidate_hit_test_geometry(world);
        }
    } else {
        if transform_changed {
            world.invalidate_transform(child);
        }
        if opacity_changed {
            world.invalidate_visual(child);
        }
        if transform_changed && sync_hit_test {
            crate::input::event::hit_test::invalidate_hit_test_geometry(world);
        }
    }
    true
}

fn order_ok(previous: Option<(bool, Fixed, u16)>, current: (bool, Fixed, u16)) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    match (previous.0, current.0) {
        (false, true) => true,
        (true, false) => false,
        (true, true) => true,
        (false, false) => {
            previous.1 > current.1 || (previous.1 == current.1 && previous.2 <= current.2)
        }
    }
}

fn reorder(world: &mut World, entity: Entity, count: usize, offset: Fixed, carousel: &Carousel) {
    let len = world.get::<Children>(entity).map_or(0, |c| c.0.len());
    let mut items: Vec<(Entity, bool, Fixed, u16)> = Vec::with_capacity(len);
    for index in 0..len {
        let Some(child) = world
            .get::<Children>(entity)
            .and_then(|children| children.0.get(index))
            .copied()
        else {
            continue;
        };
        if !world.is_alive(child) {
            continue;
        }
        if world.has::<CarouselArrow>(child) {
            items.push((child, true, Fixed::ZERO, 0));
        } else if let Some(card) = world.get::<CarouselCard>(child).copied() {
            let distance = wrap_distance(card.slot as usize, offset, count, carousel.looped).abs();
            items.push((child, false, distance, card.slot));
        }
    }
    items.sort_by(|left, right| {
        left.1.cmp(&right.1).then_with(|| {
            if left.1 {
                core::cmp::Ordering::Equal
            } else {
                right.2.cmp(&left.2).then(left.3.cmp(&right.3))
            }
        })
    });
    let ordered: Vec<Entity> = items.iter().map(|item| item.0).collect();
    let changed = world.get_mut::<Children>(entity).is_some_and(|children| {
        if children.0 == ordered {
            false
        } else {
            children.0 = ordered;
            true
        }
    });
    if changed {
        world.invalidate(entity);
    }
}

fn apply_children(
    world: &mut World,
    entity: Entity,
    carousel: &Carousel,
    count: usize,
    sync_hit_test: bool,
) {
    let width = world
        .get::<crate::ui::ComputedRect>(entity)
        .map_or(Fixed::ZERO, |rect| rect.0.w);
    let len = world.get::<Children>(entity).map_or(0, |c| c.0.len());
    let fade = carousel.side_opacity < u8::MAX;
    let mut previous_order = None;
    let mut ordered = true;
    for index in 0..len {
        let Some(child) = world
            .get::<Children>(entity)
            .and_then(|children| children.0.get(index))
            .copied()
        else {
            continue;
        };
        if !world.is_alive(child) {
            continue;
        }
        if world.has::<CarouselArrow>(child) {
            let want_hidden = !carousel.arrows;
            if want_hidden != world.has::<Hidden>(child) {
                if want_hidden {
                    world.insert(child, Hidden);
                    world.clear_subtree_dirty(child);
                    world.invalidate(entity);
                } else {
                    world.remove::<Hidden>(child);
                    world.mark_subtree_dirty(child);
                }
            }
            let key = (true, Fixed::ZERO, 0);
            if !order_ok(previous_order, key) {
                ordered = false;
            }
            previous_order = Some(key);
            continue;
        }
        let Some(card) = world.get::<CarouselCard>(child).copied() else {
            continue;
        };
        let distance = wrap_distance(card.slot as usize, carousel.offset, count, carousel.looped);
        let (transform, opacity) = card_pose(distance, width, carousel);
        apply_card_pose(world, child, transform, opacity, fade, sync_hit_test);
        let key = (false, distance.abs(), card.slot);
        if !order_ok(previous_order, key) {
            ordered = false;
        }
        previous_order = Some(key);
    }
    if !ordered {
        reorder(world, entity, count, carousel.offset, carousel);
    }
}

fn sync_carousel(world: &mut World, entity: Entity, dt: u16, reduced: bool) {
    let Some(mut carousel) = world.get::<Carousel>(entity).copied() else {
        return;
    };
    let count = tag_cards(world, entity);
    if count == 0 {
        return;
    }
    ensure_state(world, entity);
    let Some(mut state) = world.get::<CarouselState>(entity).copied() else {
        return;
    };
    let mut dirty = false;
    if state.count != count as u16 {
        state.count = count as u16;
        dirty = true;
    }
    let mut index = carousel.index as usize;
    if index >= count {
        index = if carousel.looped {
            index % count
        } else {
            count - 1
        };
        carousel.index = index as u8;
        dirty = true;
    }
    let desired = index as u8;
    if state.index != desired {
        let base = state.tween.map_or(carousel.offset, |tween| tween.to);
        let old = (state.index as usize).min(count - 1) as i32;
        let delta = cyclic_delta(old, desired as i32, count, carousel.looped);
        let target = base + Fixed::from_int(delta);
        aim(world, &mut carousel, &mut state, desired, target);
        dirty = true;
    }
    if let Some(mut tween) = state.tween {
        if reduced {
            state.tween = None;
            carousel.offset = Fixed::from_int(desired as i32);
        } else {
            tween.tick(dt);
            carousel.offset = tween.value();
            if tween.is_finished() {
                state.tween = None;
                carousel.offset = Fixed::from_int(desired as i32);
            } else {
                state.tween = Some(tween);
            }
        }
        dirty = true;
    }
    if dirty {
        if let Some(slot) = world.get_mut::<Carousel>(entity) {
            slot.index = carousel.index;
            slot.offset = carousel.offset;
        }
        world.insert(entity, state);
    }
    let settled = state.tween.is_none() && state.drag.is_none();
    apply_children(world, entity, &carousel, count, settled);
}

fn drag_pitch(carousel: &Carousel, rect: Rect) -> Fixed {
    rect.w * carousel.spacing
}

fn settle_drag(
    carousel: &mut Carousel,
    state: &mut CarouselState,
    drag: CarouselDrag,
    vx: Fixed,
) -> bool {
    let count = state.count as i32;
    if count <= 0 {
        return false;
    }
    let displacement = carousel.offset - drag.start_offset;
    let threshold = carousel.swipe_threshold.max(Fixed::ZERO);
    let mut steps = displacement.round().to_int();
    if steps == 0 && drag.horizontal == Some(true) {
        if displacement.abs() >= threshold {
            steps = if displacement > Fixed::ZERO { 1 } else { -1 };
        } else if vx.abs() >= Fixed::from_ratio(5, 10) {
            steps = if vx < Fixed::ZERO { 1 } else { -1 };
        }
    }
    let mut target_slot = drag.original_slot + steps;
    if !carousel.looped {
        target_slot = target_slot.clamp(0, count - 1);
    }
    let target_index = if carousel.looped {
        target_slot.rem_euclid(count)
    } else {
        target_slot
    } as u8;
    let target_offset = Fixed::from_int(target_slot);
    state.index = target_index;
    state.drag = None;
    carousel.index = target_index;
    if carousel.duration_ms == 0 || carousel.offset == target_offset {
        state.tween = None;
        carousel.offset = Fixed::from_int(target_index as i32);
    } else {
        state.tween = Some(Tween::ease_to(
            carousel.offset,
            target_offset,
            carousel.duration_ms,
        ));
    }
    true
}

#[crate::event]
fn carousel_drag_start(
    node: entity!(),
    _input: event!(DragStart),
    cars: query!(mut Carousel, mut CarouselState),
) -> bool {
    let Some((carousel, state)) = cars.get(node) else {
        return false;
    };
    if !carousel.swipe || state.count == 0 {
        return false;
    }
    let count = state.count as i32;
    let slot = if carousel.looped {
        carousel.offset.round().to_int()
    } else {
        carousel.offset.round().to_int().clamp(0, count - 1)
    };
    let index = if carousel.looped {
        slot.rem_euclid(count)
    } else {
        slot
    } as u8;
    state.tween = None;
    state.index = index;
    state.drag = Some(CarouselDrag {
        original_slot: slot,
        start_offset: carousel.offset,
        horizontal: None,
    });
    carousel.index = index;
    true
}

#[crate::event]
fn carousel_drag(
    node: entity!(),
    input: event!(DragMove),
    cars: query!(mut Carousel, mut CarouselState, ComputedRect),
) -> bool {
    let Some((carousel, state, rect)) = cars.get(node) else {
        return false;
    };
    let Some(mut drag) = state.drag else {
        return false;
    };
    if drag.horizontal.is_none() {
        if input.dx.abs() > input.dy.abs() {
            drag.horizontal = Some(true);
        } else if input.dy.abs() > input.dx.abs() {
            drag.horizontal = Some(false);
        }
    }
    if drag.horizontal != Some(true) {
        state.drag = Some(drag);
        return true;
    }
    let pitch = drag_pitch(carousel, rect.0);
    if pitch <= Fixed::ZERO {
        return false;
    }
    carousel.offset = drag.start_offset - input.dx / pitch;
    state.drag = Some(drag);
    true
}

#[crate::event]
fn carousel_drag_end(
    node: entity!(),
    input: event!(DragEnd),
    cars: query!(mut Carousel, mut CarouselState),
) -> bool {
    let Some((carousel, state)) = cars.get(node) else {
        return false;
    };
    let Some(drag) = state.drag.take() else {
        return false;
    };
    settle_drag(carousel, state, drag, input.vx)
}

#[crate::event]
fn carousel_drag_cancel(
    node: entity!(),
    _input: event!(DragCancel),
    cars: query!(mut Carousel, mut CarouselState),
) -> bool {
    let Some((carousel, state)) = cars.get(node) else {
        return false;
    };
    let Some(drag) = state.drag.take() else {
        return false;
    };
    settle_drag(carousel, state, drag, Fixed::ZERO)
}

fn carousel_system(world: &mut World) -> Result<(), CommandError> {
    let dt = world.resource::<DeltaTimeMs>().map_or(16, |delta| delta.0);
    let reduced = world.resource::<MotionPolicy>() == Some(&MotionPolicy::Reduced);
    world.for_each_stable::<Carousel>(|world, entity| {
        if crate::ui::branch::is_hidden_in_tree(world, entity)
            || !crate::ui::retained::enabled(world, entity)
        {
            return;
        }
        sync_carousel(world, entity, dt, reduced);
    });
    Ok(())
}

crate::ecs::system::framework_system!(carousel_system, Animation, expect = [Carousel]);

fn chevron_arrow(scope: &mut UiScope<'_>, owner: Entity, carousel: Carousel, left: bool) -> Entity {
    let (asset, label, direction) = if left {
        (ICON_CHEVRON_LEFT, "carousel prev", -1)
    } else {
        (ICON_CHEVRON_RIGHT, "carousel next", 1)
    };
    let size = carousel.arrow_size;
    let color = carousel.arrow_color;
    let arrow = scope.mount(
        element_view()
            .position(Position::Absolute)
            .left(if left {
                Dimension::px(0)
            } else {
                Dimension::percent(100)
            })
            .top(0)
            .width(ARROW_HIT_WIDTH)
            .height(Dimension::percent(100))
            .justify(JustifyContent::Center)
            .align(AlignItems::Center)
            .child(
                icon(asset)
                    .width(size)
                    .height(size)
                    .recipe(move |icon| icon.with_color(color)),
            )
            .on_world(Tap::EVENT, label, move |world, _| {
                if direction < 0 {
                    prev(world, owner);
                } else {
                    next(world, owner);
                }
            }),
    );
    if !left {
        scope.attach(
            arrow,
            WidgetTransform(Transform::translate(
                Fixed::from_int(-ARROW_HIT_WIDTH),
                Fixed::ZERO,
            )),
        );
    }
    scope.attach(arrow, CarouselArrow);
    arrow
}

fn attach(scope: &mut UiScope<'_>) {
    let owner = scope.parent();
    let Some(carousel) = scope.component::<Carousel>(owner).copied() else {
        return;
    };
    {
        let world = scope.world_mut();
        if let Some(slot) = world.get_mut::<Carousel>(owner) {
            slot.offset = Fixed::from_int(slot.index as i32);
        }
        if !world.has::<CarouselState>(owner) {
            world.insert(
                owner,
                CarouselState {
                    index: carousel.index,
                    tween: None,
                    count: 0,
                    drag: None,
                },
            );
        }
        if carousel.swipe {
            world.insert(owner, TouchAction::PanY);
        }
    }
    let left = chevron_arrow(scope, owner, carousel, true);
    let right = chevron_arrow(scope, owner, carousel, false);
    if !carousel.arrows {
        scope.attach(left, Hidden);
        scope.attach(right, Hidden);
    }
}

#[crate::view(
    component = Carousel,
    name = "Carousel",
    priority = 10,
    input = (
        carousel_drag_start::callback(),
        carousel_drag::callback(),
        carousel_drag_end::callback(),
        carousel_drag_cancel::callback()
    ),
    systems = [carousel_system::system()]
)]
fn carousel_view(carousel: component!(), theme: res!(crate::ui::Theme), paint: paint!()) {
    let color = carousel.background_color.resolve_in(&theme, paint.state());
    if color.a == 0 {
        return;
    }
    paint.draw(&DrawCommand::Fill {
        area: paint.rect(),
        transform: paint.transform(),
        quad: paint.quad(),
        color,
        radius: Fixed::ZERO,
        opa: 255,
    });
}

pub fn view() -> crate::ui::View {
    carousel_view::view().with_attach(attach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_distance_keeps_cards_around_the_focus() {
        assert_eq!(wrap_distance(0, Fixed::ZERO, 4, true), Fixed::ZERO);
        assert_eq!(wrap_distance(1, Fixed::ZERO, 4, true), Fixed::ONE);
        assert_eq!(wrap_distance(3, Fixed::ZERO, 4, true), -Fixed::ONE);
        assert_eq!(wrap_distance(0, Fixed::from_int(4), 4, true), Fixed::ZERO);
        assert_eq!(wrap_distance(3, Fixed::from_int(4), 4, true), -Fixed::ONE);
        assert_eq!(wrap_distance(3, Fixed::ZERO, 4, false), Fixed::from_int(3));
    }

    #[test]
    fn cyclic_delta_picks_shortest_loop_path() {
        assert_eq!(cyclic_delta(0, 3, 4, true), -1);
        assert_eq!(cyclic_delta(3, 0, 4, true), 1);
        assert_eq!(cyclic_delta(0, 2, 4, true), 2);
        assert_eq!(cyclic_delta(0, 3, 4, false), 3);
    }

    #[test]
    fn next_prev_loop_through_cards_and_snap_without_duration() {
        let mut world = World::new();
        let root = world.spawn_empty();
        world.insert(root, Carousel::new().with_duration_ms(0).with_looped(true));
        let cards: Vec<Entity> = (0..3)
            .map(|_| {
                let card = world.spawn_empty();
                world.insert(card, crate::ui::Parent(root));
                card
            })
            .collect();
        world.insert(root, Children(cards));

        assert!(prev(&mut world, root));
        let carousel = *world.get::<Carousel>(root).unwrap();
        assert_eq!(carousel.index, 2);
        assert_eq!(carousel.offset, Fixed::from_int(2));
        assert!(next(&mut world, root));
        let carousel = *world.get::<Carousel>(root).unwrap();
        assert_eq!(carousel.index, 0);
        assert_eq!(carousel.offset, Fixed::ZERO);
        assert!(select(&mut world, root, 2));
        let carousel = *world.get::<Carousel>(root).unwrap();
        assert_eq!(carousel.index, 2);
        assert!(next(&mut world, root));
        assert_eq!(world.get::<Carousel>(root).unwrap().index, 0);
    }

    #[test]
    fn arrows_are_hidden_by_default_and_cards_are_never_tagged_as_arrows() {
        use crate::app::App;
        use crate::ui::Children as UiChildren;
        use crate::ui::element::{carousel, view};

        let mut app = App::headless(120, 120);
        app.with_default_widgets();
        let root = app.spawn_root().id();
        let node = app.compose(root, |cx| {
            cx.mount(
                carousel()
                    .width(120)
                    .height(120)
                    .child(view().child(view()))
                    .child(view()),
            )
        });
        let children = app.world.get::<UiChildren>(node).unwrap().0.clone();
        assert_eq!(children.len(), 4);
        let arrows: Vec<Entity> = children
            .iter()
            .copied()
            .filter(|&child| app.world.has::<CarouselArrow>(child))
            .collect();
        assert_eq!(arrows.len(), 2);
        assert!(arrows.iter().all(|&arrow| app.world.has::<Hidden>(arrow)));
    }

    #[test]
    fn swipe_settles_to_nearest_looping_slot() {
        let mut carousel = Carousel::new().with_duration_ms(0).with_looped(true);
        carousel.index = 0;
        carousel.offset = -Fixed::from_ratio(6, 5);
        let mut state = CarouselState {
            index: 0,
            tween: None,
            count: 5,
            drag: Some(CarouselDrag {
                original_slot: 0,
                start_offset: Fixed::ZERO,
                horizontal: Some(true),
            }),
        };
        let drag = state.drag.take().unwrap();
        assert!(settle_drag(&mut carousel, &mut state, drag, Fixed::ZERO));
        assert_eq!(carousel.index, 4);
        assert_eq!(carousel.offset, Fixed::from_int(4));

        let mut carousel = Carousel::new().with_duration_ms(0);
        carousel.index = 0;
        carousel.offset = Fixed::from_ratio(1, 10);
        let mut state = CarouselState {
            index: 0,
            tween: None,
            count: 5,
            drag: Some(CarouselDrag {
                original_slot: 0,
                start_offset: Fixed::ZERO,
                horizontal: Some(true),
            }),
        };
        let drag = state.drag.take().unwrap();
        assert!(settle_drag(&mut carousel, &mut state, drag, Fixed::ZERO));
        assert_eq!(carousel.index, 0);
        assert_eq!(carousel.offset, Fixed::ZERO);
    }

    #[test]
    fn card_pose_scales_and_fades_by_distance() {
        let mut carousel = Carousel::new().with_side_opacity(128);
        carousel.side_scale = Fixed::HALF;
        carousel.spacing = Fixed::HALF;
        let (center, opacity) = card_pose(Fixed::ZERO, Fixed::from_int(200), &carousel);
        assert_eq!(center, Transform::IDENTITY);
        assert_eq!(opacity, 255);
        assert_eq!(
            Carousel::new().background_color,
            ThemedColor::Raw(Color::rgba(0, 0, 0, 0))
        );
        let (side, side_opacity) = card_pose(Fixed::ONE, Fixed::from_int(200), &carousel);
        assert_eq!(side.m00, Fixed::HALF);
        assert_eq!(side.tx, Fixed::from_int(100));
        assert!((side_opacity as i32 - 128).abs() <= 1);
        let (far, far_opacity) =
            card_pose(Fixed::from_ratio(5, 2), Fixed::from_int(200), &carousel);
        assert_eq!(far_opacity, 0);
        assert_eq!(far.m00, Fixed::HALF);
    }
}
