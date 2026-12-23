//! src/games on its own (see Cargo.toml). The same files Panoram builds, by path.

#[path = "../../src/games/mod.rs"]
pub mod games;

/// Keeps every game's code in the module so its size can be measured: deals, plays a little and
/// draws both games. A size probe, not the runtime's interface (that comes with the widget
/// runtime).
#[no_mangle]
pub extern "C" fn panoram_games_probe(seed: u64, said: u32) -> u32 {
    use games::{pool, solitaire, Game};
    let mut games: [Box<dyn Game>; 2] = [Box::new(solitaire::Solitaire::new(seed, said & 1 == 1, said & 2 == 2)), Box::new(pool::Pool::new(seed, pool::ai::Level::Hard))];
    let mut sum = 0u32;
    for g in games.iter_mut() {
        g.size(560.0);
        g.voice(if said & 4 == 4 { "move the red seven onto the black eight" } else { "shoot the 3 in the corner, medium" });
        g.pointer(games::Ev::Down, 40.0, 40.0);
        g.pointer(games::Ev::Up, 40.0, 40.0);
        for _ in 0..30 {
            g.step(1.0 / 60.0);
        }
        let c = g.paint(1.0);
        sum = sum.wrapping_add(c.px.len() as u32);
    }
    sum
}
