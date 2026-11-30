// Copyright © 2026 t00mietum (CryptogID: ปʬϝღถɔ4რఠΔթะ9ƾǝu)
// Licensed under GPL-2.0-only. No warranty.

// What the unit tests share: a status line with each test's ID, and scratch folders under <TMPDIR>/tukfs-hash/ that are removed even when a test fails. A run that was killed leaves its folders, and the next one sweeps them once they're a day old.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Once;
use std::time::Duration;

// Old helpers, now shared.
pub use toolkit::test_id::test_id;
pub use toolkit::testdir::Scratch;

const PREFIX: &str = "test_tukfs-hash_unit_";
// Left that long in case someone's looking at what a killed run left.
const STALE: Duration = Duration::from_secs(86_400);
static SWEEP: Once = Once::new();

/// An empty <TMPDIR>/tukfs-hash/test_tukfs-hash_unit_<TAG>_<pid>. TAG is a-z, 0-9 and _, and 2 tests never share one.
pub fn scratch(tag: &str) -> Scratch {
	let base = std::env::temp_dir().join("tukfs-hash");
	let dir = Scratch::new(&base, PREFIX, tag).unwrap_or_else(|e| panic!("scratch {tag}: {e}"));
	SWEEP.call_once(|| toolkit::testdir::sweep(&base, PREFIX, STALE));
	dir
}

/// splitmix64, so a case is a pure function of its seed on every box.
#[derive(Debug)]
pub struct Rng(u64);

impl Rng {
	/// The next number.
	pub fn next_u64(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}

	/// 0 to n - 1.
	pub fn below(&mut self, n: usize) -> usize {
		(self.next_u64() % n.max(1) as u64) as usize
	}

	/// True about once in n.
	pub fn one_in(&mut self, n: usize) -> bool {
		self.below(n) == 0
	}

	/// One of the items.
	pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
		&items[self.below(items.len())]
	}
}

/// What a fuzz run did.
#[derive(Debug)]
#[must_use = "call covers(), or the test doesn't prove its generator works"]
pub struct Fuzzed {
	pub cases: u64,
	covered: u32,
	want: u32,
	replay: bool,
}

impl Fuzzed {
	/// Checks that the generator still makes what it's meant to. Each bit of `want` is something a case must have hit. A replayed seed can't hit them all, so the check always passes for one.
	pub fn covers(&self) {
		assert!(self.replay || self.covered & self.want == self.want, "{} cases never hit {:#b}", self.cases, self.want & !self.covered);
	}
}

/// How long a run may go past its time to hit the last of `want`. A slow box, like an arm64 one under emulation, got too few cases in 1 s for a rare bit.
const FUZZ_EXTRA: Duration = Duration::from_secs(30);

fn fuzz_env(name: &str) -> Option<String> {
	std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Runs `case` over one seed after another until `TUKFS_FUZZ_SECS` of wall time is gone, 1 s when unset. Each run starts from a new seed, and a failure names its own, which `TUKFS_FUZZ_SEED` runs again alone. A case returns the coverage bits it hit, and the run goes on past its time until it has all of `want`, for up to `FUZZ_EXTRA` more.
pub fn fuzz(name: &str, want: u32, case: impl Fn(&mut Rng) -> u32) -> Fuzzed {
	let secs: f64 = fuzz_env("TUKFS_FUZZ_SECS").map_or(1.0, |s| s.parse().ok().filter(|s: &f64| s.is_finite() && *s >= 0.0).expect("TUKFS_FUZZ_SECS is seconds"));
	fuzz_for(name, want, Duration::from_secs_f64(secs), FUZZ_EXTRA, case)
}

fn fuzz_for(name: &str, want: u32, time: Duration, extra: Duration, case: impl Fn(&mut Rng) -> u32) -> Fuzzed {
	let one = |seed: u64| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&mut Rng(seed)))).unwrap_or_else(|_| panic!("{name}: seed {seed} failed; TUKFS_FUZZ_SEED={seed} runs it again"));
	if let Some(seed) = fuzz_env("TUKFS_FUZZ_SEED") {
		let seed = seed.parse().expect("TUKFS_FUZZ_SEED is a number");
		return Fuzzed { cases: 1, covered: one(seed), want, replay: true };
	}
	let until = std::time::Instant::now() + time;
	let cap = until + extra;
	let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
	let mut done = Fuzzed { cases: 0, covered: 0, want, replay: false };
	// At least a few hundred, so a busy box still gets some coverage.
	loop {
		let now = std::time::Instant::now();
		let short = done.covered & want != want;
		if done.cases >= 300 && now >= until && !(short && now < cap) {
			break;
		}
		done.covered |= one(start.wrapping_add(done.cases));
		done.cases += 1;
	}
	done
}

/// Breaks real input. Bits are flipped, the input is cut short, bytes are dropped, doubled or changed, and the bytes the parsers split on are put in.
pub fn mutate(rng: &mut Rng, input: &[u8]) -> Vec<u8> {
	const SPLICE: &[&[u8]] = &[b"\n", b"\t", b" ", b"\\", b" - ", b" -> ", b":", b"-", b"\\0040", b"\\040", b"\\777", b"\r", b"\0", b"(+1)", b"\xff", b"/", b"..", b"9999999999999999999999"];
	let mut out = input.to_vec();
	for _ in 0..=rng.below(8) {
		let at = rng.below(out.len() + 1);
		match rng.below(6) {
			0 if at < out.len() => out[at] ^= 1 << rng.below(8),
			1 => out.truncate(at),
			2 if at < out.len() => {
				out.remove(at);
			}
			3 => {
				let end = (at + rng.below(24)).min(out.len());
				out = [&out[..end], &out[at..]].concat();
			}
			4 => out = [&out[..at], rng.pick(SPLICE), &out[at..]].concat(),
			_ if at < out.len() => out[at] = rng.next_u64() as u8,
			_ => {}
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::collections::BTreeSet;
	use std::time::SystemTime;

	// A failed test's folder is removed, along with a read-only one inside it.
	#[test]
	fn scratch_removed_on_panic() {
		let _id = test_id("debap");
		let (tx, rx) = std::sync::mpsc::channel();
		let failed = std::thread::spawn(move || {
			let d = scratch("testutil_panic");
			fs::create_dir(d.join("ro")).unwrap();
			fs::write(d.join("ro/f"), "x").unwrap();
			fs::set_permissions(d.join("ro"), fs::Permissions::from_mode(0o500)).unwrap();
			tx.send(d.to_path_buf()).unwrap();
			panic!("on purpose");
		})
		.join();
		assert!(failed.is_err());
		let dir = rx.recv().unwrap();
		let base = fs::canonicalize(std::env::temp_dir()).unwrap().join("tukfs-hash");
		assert_eq!(dir.parent(), Some(base.as_path()));
		assert!(fs::symlink_metadata(&dir).is_err(), "{} is still there", dir.display());
	}

	#[test]
	fn a_case_is_its_seed() {
		let _id = test_id("deebc");
		let run = |seed| {
			let mut r = Rng(seed);
			mutate(&mut r, b"M\t/home/u/a\nR\t/home/u/b\t/home/u/c\n")
		};
		assert_eq!(run(7), run(7));
		assert!((0..50).map(run).collect::<BTreeSet<_>>().len() > 40);
		let mut r = Rng(0);
		// Pinned, so a change to the generator shows here first.
		assert_eq!(r.next_u64(), 0xe220_a839_7b1d_cdaf);
		let hit = std::cell::Cell::new(0u64);
		let f = fuzz("self", 0b111, |r| {
			hit.set(hit.get() + 1);
			1 << r.below(3)
		});
		assert_eq!(f.cases, hit.get());
		assert!(f.cases >= 300);
		f.covers();
	}

	// Out of time with a bit still missing, the run goes on until the bit is hit, and no further. One that never comes still fails, once the extra is gone.
	#[test]
	fn a_rare_bit_is_waited_for() {
		let _id = test_id("df3h9");
		let n = std::cell::Cell::new(0u64);
		let late = |_: &mut Rng| {
			n.set(n.get() + 1);
			if n.get() == 5000 { 0b11 } else { 0b01 }
		};
		let f = fuzz_for("late", 0b11, Duration::ZERO, Duration::from_secs(600), late);
		assert_eq!(f.cases, 5000);
		f.covers();
		let f = fuzz_for("never", 0b11, Duration::ZERO, Duration::from_millis(50), |_| 1);
		assert!(f.cases >= 300);
		assert!(std::panic::catch_unwind(|| f.covers()).is_err());
	}

	// Of these, only the old folder of a pid that's gone is removed.
	#[test]
	#[cfg_attr(miri, ignore = "Miri can't start a process")]
	fn sweep_dead_runs_only() {
		let _id = test_id("debaq");
		let d = scratch("testutil_sweep");
		let mut child = std::process::Command::new("true").spawn().unwrap();
		let dead = child.id();
		child.wait().unwrap();
		let old = SystemTime::now() - 2 * STALE;
		let make = |name: &str, age: Option<SystemTime>| {
			let p = d.join(name);
			fs::create_dir(&p).unwrap();
			fs::write(p.join("f"), "x").unwrap();
			if let Some(t) = age {
				fs::File::open(&p).unwrap().set_modified(t).unwrap();
			}
			p
		};
		let gone = make(&format!("{PREFIX}old_{dead}"), Some(old));
		let young = make(&format!("{PREFIX}young_{dead}"), None);
		let live = make(&format!("{PREFIX}live_1"), Some(old));
		let odd = make(&format!("{PREFIX}Odd-one_{dead}"), Some(old));
		let target = make("target", Some(old));
		let link = d.join(format!("{PREFIX}link_{dead}"));
		std::os::unix::fs::symlink(&target, &link).unwrap();
		toolkit::testdir::sweep(&d, PREFIX, STALE);
		assert!(fs::symlink_metadata(&gone).is_err());
		for p in [&young, &live, &odd, &target] {
			assert!(p.join("f").exists(), "{}", p.display());
		}
		assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
		// A link named like one is refused even when it's old.
		assert!(toolkit::testdir::safe_remove(&link, &d, PREFIX).is_err());
		assert!(target.join("f").exists());
		// Not under the base it's given, so it's left.
		assert!(toolkit::testdir::safe_remove(&young, &d.join("elsewhere"), PREFIX).is_err());
		assert!(young.exists());
	}
}
