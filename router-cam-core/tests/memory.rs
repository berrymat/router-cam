//! A big, detailed relief must be worked out within the memory the app gives a plugin
//! (128 MiB), in files it lets a plugin write (1 MiB), with a path it can draw.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use router_cam_core::camjob::{apply, build_with, default_job};
use router_cam_core::gcode::MAX_FILE;
use router_cam_core::relief::Mesh;
use serde_json::json;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(NOW.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Relaxed);
        System.dealloc(p, l)
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

// (one test only: what other tests take at the same time would be counted too)
#[test]
fn a_big_detailed_relief_stays_within_the_apps_limits() {
    let (size, n) = (305.0, 88usize);
    // a surface that goes up and down all over
    let bump = |i: usize, j: usize| 4.0 + ((i * 7919 + j * 104_729 + i * j * 31) % 1000) as f64 / 200.0;
    let mut mesh = Mesh { positions: Vec::new(), triangles: Vec::new(), tolerance: 0.0 };
    for j in 0..=n {
        for i in 0..=n {
            mesh.positions.push([size * i as f64 / n as f64, size * j as f64 / n as f64, bump(i, j)]);
        }
    }
    for j in 0..n {
        for i in 0..n {
            let k = (j * (n + 1) + i) as u32;
            let up = k + n as u32 + 1;
            mesh.triangles.extend([[k, k + 1, up + 1], [k, up + 1, up]]);
        }
    }
    let bodies = HashMap::from([(String::new(), mesh)]);
    for ball in [
        json!({"number": 4, "kind": "ball nose", "diameter": 3.175}),
        json!({"number": 4, "kind": "tapered ball nose", "diameter": 6.35, "tip_radius": 0.794, "taper": 5.38}),
    ] {
        let mut job = default_job();
        apply(&mut job, "tool", &json!({"number": 3, "diameter": 6.35}), None).unwrap();
        apply(&mut job, "tool", &ball, None).unwrap();
        apply(&mut job, "relief", &json!({"name": "big", "tool": 4, "rough_tool": 3, "stepover": 0.1}), None).unwrap();
        apply(&mut job, "setup", &json!({"thickness": 19}), None).unwrap();
        let before = NOW.load(Relaxed);
        PEAK.store(before, Relaxed);
        let b = build_with(&job, &HashMap::new(), &bodies, "big").unwrap();
        let took = (PEAK.load(Relaxed) - before) >> 20;
        assert!(took < 100, "{took} MiB");
        assert!(b.files.len() > 5 && b.files.iter().all(|f| f.1.len() <= MAX_FILE && f.1.len() > MAX_FILE / 10), "{:?}", b.files.iter().map(|f| f.1.len()).collect::<Vec<_>>());
        assert!(b.picture.len() <= MAX_FILE && b.picture.ends_with("</svg>\n"), "{}", b.picture.len());
        assert!(b.cut_picture().len() <= 1 << 20);
        // the app refuses a 3D sketch of more than 20,000 lines
        let drawn: usize = b.path.iter().map(|s| s.1.len()).sum();
        assert!((1000..20_000).contains(&drawn), "{drawn}");
        assert!(b.program.text.is_empty() && b.program.lines > 100_000);
    }
}
