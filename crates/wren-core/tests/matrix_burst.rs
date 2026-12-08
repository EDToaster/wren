use wren_core::protocol::{Action, KeyCode};
use wren_core::{CorneMatrixMap, Debouncer, DynamicConfig, HidReport, KeymapEngine, SplitHalf};

#[test]
fn sixteen_switches_in_rapid_four_key_rolls_preserve_every_transition() {
    let mut cfg = DynamicConfig::corne_default();
    let mut matrix = [[false; 6]; 4];
    let mut deb = Debouncer::new();
    let mut engine = KeymapEngine::new();
    let mut last = HidReport::EMPTY;
    for local in 0..16 {
        let pos = CorneMatrixMap::key_index(SplitHalf::Left, local / 6, local % 6).unwrap();
        cfg.set_key(0, pos, Action::key(KeyCode(4 + local as u16)))
            .unwrap();
    }
    let mut now = 0;
    for group in (0..256).map(|i| (i % 4) * 4) {
        for pressed in [true, false] {
            for key in group..group + 4 {
                matrix[key / 6][key % 6] = pressed;
            }
            assert_eq!(deb.update(&matrix, now).count(), 0);
            now += if pressed { 1 } else { 10 };
            let edges = deb.update(&matrix, now).collect::<Vec<_>>();
            assert_eq!(edges.len(), 4);
            for (i, edge) in edges.into_iter().enumerate() {
                let pos = CorneMatrixMap::key_index(SplitHalf::Left, edge.row, edge.col).unwrap();
                let out = engine.handle_key_event(pos, edge.pressed, now, &cfg);
                let [next] = out.reports.as_slice() else {
                    panic!("missed or extra report")
                };
                let usage = (4 + group + i) as u8;
                assert_eq!(next.keys.contains(&usage), pressed);
                assert_ne!(last.keys.contains(&usage), pressed);
                last = *next;
            }
            now += 1;
        }
        assert_eq!(last, HidReport::EMPTY);
    }
    assert!(engine.is_idle());
}
