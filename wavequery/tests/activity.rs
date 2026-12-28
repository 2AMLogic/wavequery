//! The switching-activity summary holds a fixed amount of state while the
//! number of changes grows: the bytes the process allocates while it runs
//! are counted here, through its allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use wavequery::activity::summarize;
use wavequery::parse_vcd;

/// The system allocator, counting the bytes it hands out.
struct Counting;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A 16-bit bus written once a tick from 0 to `changes`, each value unlike
/// the one before it.
fn bus(changes: u32) -> String {
    let mut vcd = String::from("$var reg 16 ! bus [15:0] $end $enddefinitions $end #0 b0 !");
    for i in 1..=changes {
        // An odd multiplier permutes the 16-bit values.
        let value = (i as u16).wrapping_mul(7919);
        vcd.push_str(&format!("\n#{i} b{value:016b} !"));
    }
    vcd
}

/// The bytes allocated while `run` executes.
fn allocated_during(run: impl FnOnce()) -> usize {
    let before = ALLOCATED.load(Ordering::Relaxed);
    run();
    ALLOCATED.load(Ordering::Relaxed) - before
}

#[test]
fn the_summary_allocates_the_same_whatever_the_number_of_changes() {
    let run = |changes: u32| {
        let trace = parse_vcd(bus(changes).as_bytes()).unwrap();
        let signal = trace.declarations()[0].signal;
        let timeline = trace.transitions(signal).unwrap();
        allocated_during(|| {
            summarize(timeline, 16, 0, u64::from(changes), 16).unwrap();
        })
    };
    let small = run(1_000);
    let large = run(100_000);
    println!(
        "a 16-bit bus with one write a tick: the summary of 1 000 and of 100 000 changes \
         each allocated {small} bytes with 16 distinct values counted"
    );
    assert!(small > 0);
    assert_eq!(small, large, "the summary state grows with the changes");
}
