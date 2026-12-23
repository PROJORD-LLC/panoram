//! The web orb draws what Panoram's bar draws: the orb alone while working, the small orb
//! circling it while waiting on the network, and one still frame with Reduce Motion.

use orb_web::*;

const W: u32 = 120;

fn draw(id: u32, t: f32, reduce: bool) -> Vec<u8> {
    // With Reduce Motion the page draws one frame and no more (orb-loader.js).
    let dt = if reduce { 0.0 } else { 1.0 / 60.0 };
    let p = orb_draw(id, dt, t, reduce as u32, W, W, W as f32 / 60.0);
    unsafe { std::slice::from_raw_parts(p, (W * W * 4) as usize) }.to_vec()
}

/// Covered pixels beyond `r` device pixels from the centre.
fn outside(px: &[u8], r: f32) -> usize {
    (0..W * W)
        .filter(|i| {
            let (x, y) = ((i % W) as f32 + 0.5 - W as f32 / 2.0, (i / W) as f32 + 0.5 - W as f32 / 2.0);
            px[*i as usize * 4 + 3] > 128 && x.hypot(y) > r
        })
        .count()
}

fn loader(kind: u32) -> u32 {
    let id = orb_new(0.0);
    orb_colors(id, 112.0, 214.0, 255.0, 18.0, 104.0, 255.0, 196.0, 178.0, 255.0);
    orb_kind(id, kind, 0.0);
    id
}

#[test]
fn loading_is_the_orb_alone() {
    let id = loader(0);
    let mut px = Vec::new();
    for f in 0..120 {
        px = draw(id, f as f32 / 60.0, false);
    }
    let c = ((W / 2 * W + W / 2) * 4) as usize;
    assert!(px[c + 3] > 240 && px[c + 2] > px[c], "a blue orb in the middle");
    // The orb is 32 of 60 across: nothing solid past its breathing edge.
    assert_eq!(outside(&px, 18.5 * W as f32 / 60.0), 0);
    orb_free(id);
}

#[test]
fn internet_has_the_small_orb_circling() {
    let id = loader(1);
    let mut seen = 0;
    for f in 0..240 {
        seen = seen.max(outside(&draw(id, f as f32 / 60.0, false), 18.5 * W as f32 / 60.0));
    }
    assert!(seen > 20, "the small orb shows beside the orb ({seen})");
    orb_free(id);
}

#[test]
fn reduce_motion_holds_still() {
    let id = loader(1);
    let a = draw(id, 2.0, true);
    let b = draw(id, 4.7, true);
    assert!(outside(&a, 18.5 * W as f32 / 60.0) > 20, "the small orb shows, still");
    assert!(a == b, "the same frame at any time");
    orb_free(id);
}
