//! Convert either input source to one pointer, or to one exclusive spatial
//! operation. Use display time for debounce so recognition is frame-rate independent.
use glam::Vec3;

#[derive(Clone, Copy)]
struct Hand {
    palm: Vec3,
    thumb: Vec3,
    tips: [Vec3; 4],
    pinch: Option<[f32; 4]>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    #[default]
    Open,
    Index,
    Middle,
    Ring,
    Fist,
}
use Gesture::*;

impl Hand {
    fn gesture(self, previous: Gesture, armed: bool) -> Gesture {
        let held = |g| previous == g || !armed;
        let radius = if held(Fist) { 0.062 } else { 0.048 };
        if self
            .tips
            .iter()
            .all(|tip| tip.distance(self.palm) <= radius)
        {
            return Fist;
        }
        // FB strengths are in [0, 1]. Otherwise compare tracked tips in metres.
        for (i, g) in [Index, Middle, Ring].into_iter().enumerate() {
            let pinched = match self.pinch {
                Some(strength) => strength[i] >= if held(g) { 0.45 } else { 0.82 },
                None => self.tips[i].distance(self.thumb) <= if held(g) { 0.030 } else { 0.018 },
            };
            if pinched {
                return g;
            }
        }
        Open
    }
}

#[derive(Default)]
struct Filter {
    armed: bool,
    active: Gesture,
    candidate: Gesture,
    since: i64,
}

impl Filter {
    fn update(&mut self, hand: Option<Hand>, now: i64) -> Gesture {
        let Some(hand) = hand else {
            *self = Self::default();
            return Open;
        };
        let next = hand.gesture(self.active, self.armed);
        if !self.armed {
            // Arriving with the fingers already together must not click.
            self.armed = next == Open;
        } else if self.candidate != next {
            self.candidate = next;
            self.since = now;
        } else {
            let delay_ms = match next {
                Open => 24,
                Ring => 120, // Includes the close-window chord.
                _ => 55,
            };
            if now - self.since >= delay_ms * 1_000_000 {
                self.active = next;
            }
        }
        self.active
    }
}

#[derive(Debug, PartialEq)]
enum Command {
    Cancel,
    Touch,
    Pointer {
        side: usize,
        trigger: bool,
        grip: bool,
        a: bool,
        b: bool,
        stick_click: bool,
    },
    Scale([Vec3; 2]),
    Grab([Vec3; 2]),
}

#[derive(Default)]
pub(crate) struct Hands {
    filters: [Filter; 2],
    owner: Option<usize>,
    dual: bool,
    touch: bool,
    last: Option<i64>,
}

impl Hands {
    fn route(&mut self, now: i64, touch: bool, hands: [Option<Hand>; 2]) -> Command {
        if touch {
            let cancel = self.owner.is_some() || self.dual;
            *self = Self {
                touch: true,
                ..Self::default()
            };
            return if cancel {
                Command::Cancel
            } else {
                Command::Touch
            };
        }
        if std::mem::take(&mut self.touch)
            || self
                .last
                .replace(now)
                .is_some_and(|t| now - t > 250_000_000)
            || self.owner.is_some_and(|i| hands[i].is_none())
            || (0..2).any(|i| hands[i].is_none() && self.filters[i].active != Open)
        {
            *self = Self::default();
            return Command::Cancel;
        }
        let previous = self.filters.each_ref().map(|f| f.active);
        let active = std::array::from_fn(|i| self.filters[i].update(hands[i], now));
        if (0..2).any(|i| previous[i] != Open && active[i] != Open && previous[i] != active[i]) {
            // A pinch turning directly into a fist is cancellation, not button-up.
            *self = Self::default();
            return Command::Cancel;
        }
        let [left, right] = active;
        if matches!((left, right), (Index, Index) | (Fist, Fist)) {
            self.dual = true;
            self.owner = None;
            return if left == Index {
                Command::Scale(hands.map(|h| h.unwrap().tips[0]))
            } else {
                Command::Grab(hands.map(|h| h.unwrap().palm))
            };
        }
        // The last hand released after a two-hand operation must not click.
        if self.dual {
            self.dual = left != Open || right != Open;
            return Command::Cancel;
        }
        let pending = self.filters.each_ref().map(|f| f.candidate);
        if pending == [Index; 2] || pending == [Fist; 2] {
            // Preserve focus and suppress Trigger while the chord settles.
            return Command::Cancel;
        }
        if hands.iter().all(Option::is_none) {
            return Command::Cancel;
        }
        if left != Open && left != Fist && right != Open {
            self.dual = true; // Ambiguous chord, wait for both hands to open.
            return Command::Cancel;
        }
        // Retain the pointing hand through button-up. A left modifier targets
        // the right-hand ray when available.
        let side = if left == Index || hands[1].is_none() {
            0
        } else if left != Open || right != Open {
            1
        } else {
            self.owner.unwrap_or(1)
        };
        self.owner = Some(side);
        Command::Pointer {
            side,
            trigger: left == Index || right == Index,
            grip: matches!(left, Fist | Ring),
            a: right == Middle,
            b: matches!(left, Middle | Ring),
            stick_click: right == Ring,
        }
    }
}

#[cfg(target_os = "android")]
mod xr {
    use super::super::spatial::Motion;
    use super::*;
    use glam::Quat;
    use xr_runtime::{
        Controller, Frame, HandState,
        openxr::{HandJoint as Joint, Posef, SpaceLocationFlags as Flags},
    };

    fn position(pose: Posef) -> Vec3 {
        let p = pose.position;
        Vec3::new(p.x, p.y, p.z)
    }

    fn rotation(pose: Posef) -> Quat {
        let q = pose.orientation;
        Quat::from_xyzw(q.x, q.y, q.z, q.w)
    }

    fn read(state: &HandState) -> Option<Hand> {
        if state.system_gesture
            || state
                .pinch
                .is_some_and(|p| p.iter().any(|x| !x.is_finite()))
        {
            return None;
        }
        let joint = |id: Joint| {
            let joint = state.joints[id.into_raw() as usize];
            let p = position(joint.pose);
            (p.is_finite() && joint.location_flags.contains(Flags::POSITION_VALID)).then_some(p)
        };
        if !state.joints[Joint::PALM.into_raw() as usize]
            .location_flags
            .contains(Flags::POSITION_TRACKED)
        {
            return None;
        }
        Some(Hand {
            palm: joint(Joint::PALM)?,
            thumb: joint(Joint::THUMB_TIP)?,
            tips: [
                joint(Joint::INDEX_TIP)?,
                joint(Joint::MIDDLE_TIP)?,
                joint(Joint::RING_TIP)?,
                joint(Joint::LITTLE_TIP)?,
            ],
            pinch: state.pinch,
        })
    }

    fn aim(frame: &Frame, side: usize, palm: Vec3) -> Option<Posef> {
        if let Some(ray) = frame.hands[side].as_ref()?.aim {
            return (position(ray).is_finite() && rotation(ray).is_normalized()).then_some(ray);
        }
        // EXT-only fallback from the ipsilateral shoulder through the palm.
        // Pointing along a finger would bend the ray during a pinch.
        let eye = frame.views[side].pose;
        let shoulder = position(eye) + rotation(eye) * Vec3::new([-0.14, 0.14][side], -0.18, 0.);
        let direction = (palm - shoulder).try_normalize()?;
        let q = Quat::from_rotation_arc(Vec3::NEG_Z, direction);
        let mut ray = Posef::IDENTITY;
        [ray.position.x, ray.position.y, ray.position.z] = palm.to_array();
        [
            ray.orientation.x,
            ray.orientation.y,
            ray.orientation.z,
            ray.orientation.w,
        ] = q.to_array();
        Some(ray)
    }

    impl Hands {
        pub(crate) fn sample(&mut self, frame: &Frame) -> (Option<Controller>, Option<Motion>) {
            let hands = if frame.controller.is_some() {
                [None; 2]
            } else {
                frame.hands.each_ref().map(|s| s.as_ref().and_then(read))
            };
            match self.route(
                frame.predicted_display_time.as_nanos(),
                frame.controller.is_some(),
                hands,
            ) {
                Command::Touch => (frame.controller, None),
                Command::Cancel => (None, None),
                Command::Scale([left, right]) => (None, Some(Motion::Scale { left, right })),
                Command::Grab([left, right]) => (None, Some(Motion::Grab { left, right })),
                Command::Pointer {
                    side,
                    trigger,
                    grip,
                    a,
                    b,
                    stick_click,
                } => (
                    aim(frame, side, hands[side].unwrap().palm).map(|aim| Controller {
                        aim,
                        trigger: u8::from(trigger) as f32,
                        grip: u8::from(grip) as f32,
                        a,
                        b,
                        stick_click,
                        stick: [0.; 2],
                    }),
                    None,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command::*, *};

    fn pose(x: f32, g: Gesture) -> Hand {
        let palm = Vec3::new(x, -0.2, -0.4);
        let thumb = palm + Vec3::Y * 0.06;
        let mut tips = [palm + Vec3::Y * 0.110; 4];
        match g {
            Open => {}
            Index => tips[0] = thumb,
            Middle => tips[1] = thumb,
            Ring => tips[2] = thumb,
            Fist => tips.fill(palm + Vec3::Y * 0.035),
        }
        Hand {
            palm,
            thumb,
            tips,
            pinch: None,
        }
    }

    fn pair(left: Gesture, right: Gesture) -> [Option<Hand>; 2] {
        [Some(pose(-0.2, left)), Some(pose(0.2, right))]
    }

    #[test]
    fn pinch_requires_neutral_and_stable_edges() {
        let mut f = Filter::default();
        let mut step = |ms, gap| {
            let mut h = pose(0., Index);
            h.tips[0].x = gap;
            f.update(Some(h), ms * 1_000_000_i64)
        };
        assert_eq!(step(0, 0.), Open);
        assert_eq!(step(70, 0.), Open);
        assert_eq!(step(80, 0.04), Open);
        assert_eq!(step(90, 0.01), Open);
        assert_eq!(step(115, 0.04), Open);
        assert_eq!(step(140, 0.01), Open);
        assert_eq!(step(200, 0.01), Index);
        assert_eq!(step(250, 0.026), Index);
        assert_eq!(step(260, 0.035), Index);
        assert_eq!(step(290, 0.035), Open);
        let mut fb = pose(0., Open);
        fb.pinch = Some([0.7, 0., 0., 0.]);
        assert_eq!(fb.gesture(Open, true), Open);
        assert_eq!(fb.gesture(Index, true), Index);
    }

    #[test]
    fn chords_share_the_touch_mapping() {
        for (l, r, buttons) in [
            (Fist, Index, [true, true, false, false, false]),
            (Open, Middle, [false, false, true, false, false]),
            (Middle, Open, [false, false, false, true, false]),
            (Fist, Middle, [false, true, true, false, false]),
            (Ring, Open, [false, true, false, true, false]),
            (Fist, Ring, [false, true, false, false, true]),
            (Open, Ring, [false, false, false, false, true]),
        ] {
            let mut hands = Hands::default();
            hands.route(0, false, pair(Open, Open));
            hands.route(10_000_000, false, pair(l, r));
            let [trigger, grip, a, b, stick_click] = buttons;
            assert_eq!(
                hands.route(135_000_000, false, pair(l, r)),
                Pointer {
                    side: 1,
                    trigger,
                    grip,
                    a,
                    b,
                    stick_click
                }
            );
        }
    }

    #[test]
    fn spatial_gestures_own_input_until_both_release() {
        for g in [Index, Fist] {
            let mut hands = Hands::default();
            hands.route(0, false, pair(Open, Open));
            hands.route(10_000_000, false, pair(g, g));
            let [left, right] = [pose(-0.28, g), pose(0.32, g)];
            assert_eq!(
                hands.route(70_000_000, false, [Some(left), Some(right)]),
                if g == Index {
                    Scale([left.tips[0], right.tips[0]])
                } else {
                    Grab([left.palm, right.palm])
                }
            );
            hands.route(90_000_000, false, pair(Open, g));
            assert_eq!(hands.route(120_000_000, false, pair(Open, g)), Cancel);
            hands.route(130_000_000, false, pair(Open, Open));
            assert_eq!(hands.route(160_000_000, false, pair(Open, Open)), Cancel);
            assert!(matches!(
                hands.route(170_000_000, false, pair(Open, Open)),
                Pointer { trigger: false, .. }
            ));
        }
        let mut hands = Hands::default();
        hands.route(0, false, pair(Open, Open));
        hands.route(10_000_000, false, pair(Index, Open));
        hands.route(50_000_000, false, pair(Index, Index));
        assert_eq!(hands.route(70_000_000, false, pair(Index, Index)), Cancel);
        assert!(matches!(
            hands.route(110_000_000, false, pair(Index, Index)),
            Scale(_)
        ));
        assert_eq!(hands.route(590_000_000, false, pair(Open, Index)), Cancel);
    }

    #[test]
    fn pending_chords_keep_focus_and_pinching_into_a_fist_cancels() {
        let mut hands = Hands::default();
        hands.route(0, false, pair(Open, Open));
        assert!(matches!(
            hands.route(10_000_000, false, pair(Index, Open)),
            Pointer {
                side: 1,
                trigger: false,
                ..
            }
        ));
        assert_eq!(hands.route(20_000_000, false, pair(Index, Index)), Cancel);
        assert_eq!(hands.route(30_000_000, false, pair(Fist, Fist)), Cancel);
        hands.route(40_000_000, false, pair(Open, Index));
        assert!(matches!(
            hands.route(100_000_000, false, pair(Open, Index)),
            Pointer { trigger: true, .. }
        ));
        hands.route(110_000_000, false, pair(Open, Fist));
        assert_eq!(hands.route(170_000_000, false, pair(Open, Fist)), Cancel);
    }

    #[test]
    fn tracking_loss_and_touch_handoff_cancel_the_press() {
        let mut hands = Hands::default();
        let pinch = pair(Index, Open);
        hands.route(0, false, pair(Open, Open));
        hands.route(10_000_000, false, pinch);
        assert!(matches!(
            hands.route(70_000_000, false, pinch),
            Pointer {
                side: 0,
                trigger: true,
                ..
            }
        ));
        assert_eq!(hands.route(90_000_000, false, [None, pinch[1]]), Cancel);
        hands.route(100_000_000, false, pinch);
        assert!(matches!(
            hands.route(180_000_000, false, pinch),
            Pointer { trigger: false, .. }
        ));
        assert_eq!(hands.route(190_000_000, true, pinch), Cancel);
        assert_eq!(hands.route(200_000_000, true, pinch), Touch);
        assert_eq!(hands.route(210_000_000, false, pinch), Cancel);
        assert!(matches!(
            hands.route(220_000_000, false, pinch),
            Pointer { trigger: false, .. }
        ));
    }
}
