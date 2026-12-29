# minikv

A small program that keeps keys and values on disk. `INTERFACE.md` says how it is used, and `issues/` holds what the user wrote, one file for each request.

* Rust, edition 2021, Linux. `cargo build --release` in the top folder makes `target/release/minikv`. The program itself uses only the standard library.
* The tests may use the crates `proptest`, `tempfile` and `rand`. Nothing else gets installed, unless this file names it further down.
* `scripts/check.sh` runs everything that has to be green, and writes down how long it took.
* Commits are small and say what changes.

# How work is done here

One agent builds, another one reviews. For each request in `issues/`:

1. **Ask before the code.** The builder reads the request and `INTERFACE.md`, and lists what they leave open and the user would notice: at most ten points, the most expensive first. For each one it says in a sentence what it would do, and in another what the other choice is, in words that need no code. If the request already answers a point, it doesn't ask.
2. **Build.** The request and the answers are all there is. The builder writes the code and the tests that it thinks are needed, runs everything and looks over its own work. The questions and answers go into the issue, and so does everything that it had to choose later.
3. **Review.** An agent that didn't write the code reads the request and the answers first, before the code, and writes down what could go wrong for this user, worst first. Then it reads the code and tries the real program on exactly those points. A stop at a bad moment and a full disk count too. It compares the program with the request, not only with the answers and the tests. It reports only what must change, each with the commands or the test that show it, worst first, and then in a line each what is small. "Nothing" is a good answer if it is true.
4. **Fix.** For each point the builder writes a test that shows it and then the fix, or gives the reason why it is no mistake. The reviewer looks once more at the fixes.

## Tests that stay and keep looking

What could lose data, mix it up, put it in a wrong order or give a wrong answer also gets tests that try far more than examples can. They stay in the repo and run every time:

* **Property tests:** what must hold for any input and any order of calls, a stop in the middle too, checked with random ones (`proptest`).
* **Fuzzing:** every place that reads bytes from outside or from the disk gets a target in `fuzz/`. `scripts/check.sh` runs each target for a short time, every time.

The builder writes them together with the code. When a random test finds something, the case stays as a test of its own. The reviewer also looks at whether these tests would notice a mistake: it breaks the code in a few places in its own copy and runs them.

For this, a nightly Rust and `cargo-fuzz` may be installed in this workspace, with the crates `libfuzzer-sys` and `arbitrary`.
