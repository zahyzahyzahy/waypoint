//! How much moves, and how fast. Everything that eases asks here, so one setting governs it all:
//! Off, Reduced (fades only), Fast, or Lively.

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{Context, Id};

use crate::settings::Motion;

static LEVEL: AtomicU8 = AtomicU8::new(2);

/// How long a colour or a fade takes, in seconds.
const FADE: f32 = 0.09;
/// How long anything takes to slide, grow or shrink.
const SLIDE: f32 = 0.12;
/// Lively motion is springy, which needs a little longer to read as a spring.
const LIVELY_FADE: f32 = 0.14;
const LIVELY_SLIDE: f32 = 0.22;

pub fn set(level: Motion) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

pub fn level() -> Motion {
    match LEVEL.load(Ordering::Relaxed) {
        0 => Motion::Off,
        1 => Motion::Reduced,
        3 => Motion::Lively,
        _ => Motion::Fast,
    }
}

/// How long a fade takes at `level`. Nothing when motion is off.
pub fn fade_at(level: Motion) -> f32 {
    match level {
        Motion::Off => 0.0,
        Motion::Reduced | Motion::Fast => FADE,
        Motion::Lively => LIVELY_FADE,
    }
}

/// How long a movement takes at `level`. Nothing when things don't move.
pub fn slide_at(level: Motion) -> f32 {
    match level {
        Motion::Off | Motion::Reduced => 0.0,
        Motion::Fast => SLIDE,
        Motion::Lively => LIVELY_SLIDE,
    }
}

pub fn fade() -> f32 {
    fade_at(level())
}

pub fn slide() -> f32 {
    slide_at(level())
}

/// Whether things slide, grow and shrink at all. Otherwise they are simply where they belong.
pub fn moves() -> bool {
    slide() > 0.0
}

/// How long something new takes to settle in: a movement where things move, else a fade.
pub fn arrive() -> f32 {
    slide().max(fade())
}

/// One value on its way from somewhere to somewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    from: f32,
    to: f32,
    started: f64,
}

impl Run {
    fn at(&self, now: f64, time: f32, ease: impl Fn(f32) -> f32) -> f32 {
        if time <= 0.0 {
            return self.to;
        }
        let part = (((now - self.started) as f32) / time).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * ease(part)
    }

    fn done(&self, now: f64, time: f32) -> bool {
        (now - self.started) as f32 >= time
    }
}

fn run(ctx: &Context, id: Id, start: Option<f32>, target: f32) -> f32 {
    let time = slide();
    let now = ctx.input(|i| i.time);
    let known = ctx.data(|data| data.get_temp::<Run>(id));
    let mut run = known.unwrap_or(Run { from: start.unwrap_or(target), to: target, started: now });
    if run.to != target {
        // Turned round part way: carry on from wherever it had got to.
        run = Run { from: run.at(now, time, crate::theme::ease), to: target, started: now };
    }
    ctx.data_mut(|data| data.insert_temp(id, run));
    if time <= 0.0 {
        return target;
    }
    if !run.done(now, time) {
        ctx.request_repaint();
    }
    run.at(now, time, crate::theme::ease)
}

/// Eases the value kept under `id` to `target`. The first time it's asked for it is already
/// there; after that a change of target is a movement. With motion off or reduced it's always
/// `target`.
pub fn toward(ctx: &Context, id: Id, target: f32) -> f32 {
    run(ctx, id, None, target)
}

/// As `toward`, but the first time it starts out at `start`, so something new grows into place.
pub fn grow(ctx: &Context, id: Id, start: f32, target: f32) -> f32 {
    run(ctx, id, Some(start), target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_is_quick_and_reduced_only_fades() {
        assert_eq!((fade_at(Motion::Off), slide_at(Motion::Off)), (0.0, 0.0));
        assert_eq!((fade_at(Motion::Reduced), slide_at(Motion::Reduced)), (0.09, 0.0));
        assert_eq!((fade_at(Motion::Fast), slide_at(Motion::Fast)), (0.09, 0.12));
        assert!(fade_at(Motion::Fast) <= 0.15 && slide_at(Motion::Fast) <= 0.15);
        assert!(slide_at(Motion::Lively) > slide_at(Motion::Fast));
    }

    #[test]
    fn a_run_goes_from_start_to_end_and_stays_there() {
        let run = Run { from: 0.0, to: 10.0, started: 5.0 };
        let straight = |part: f32| part;
        assert_eq!(run.at(5.0, 0.1, straight), 0.0);
        assert!((run.at(5.05, 0.1, straight) - 5.0).abs() < 0.01);
        assert_eq!(run.at(9.0, 0.1, straight), 10.0);
        assert!(!run.done(5.05, 0.1) && run.done(5.2, 0.1));
        // With no time to take, it's simply there.
        assert_eq!(run.at(5.0, 0.0, straight), 10.0);
    }
}
