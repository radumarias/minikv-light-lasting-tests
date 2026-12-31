# minikv, built in the light way with lasting tests

Like the light way: questions first, own tests, and one review by a second AI. The project also keeps random tests, fuzzing and simulated power cuts. Each change has to pass them and add to them.

minikv is a small program that stores values under names, on one computer or on several. It was built from nothing **four times, each time in another way of working**, and changed in the same way ten more times. It has the fewest weak spots of the four ways, less than half of those left by working without a method. It cost a little more than three times as much.

* **[The timeline](TIMELINE.md):** each request with its commits, what was found while it was built, and what got through.
* **[The page](https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q)** shows the same with a moving diagram. Its source is in `docs/`.

> **This is an example, not a program to use.** It has 14 known weak spots, some of which can lose data, and they were left in on purpose. An AI also played the person who asked, answered and approved. Nobody real reviewed this code.

## The four ways

| | Model and effort | AI, at list price | Time | Weak spots left | Clean code, 1 to 5 | Code and timeline | Page |
|---|---|---:|---:|---:|---:|---|---|
| Plain | the same, high | $31.45 | 1 h 46 min | 44 points | 4.05 | [minikv-plain](https://github.com/radumarias/minikv-plain), [timeline](https://github.com/radumarias/minikv-plain/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/Hb2oZk1xbA2sgMMWGqRCwu) |
| Light | the same, high | $62.85 | 3 h 26 min | 31.5 points | 3.62 | [minikv-light](https://github.com/radumarias/minikv-light), [timeline](https://github.com/radumarias/minikv-light/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC) |
| **Light with lasting tests, this one** | the same, high | $103.31 | 8 h 53 min | 19.5 points | 3.75 | [minikv-light-lasting-tests](https://github.com/radumarias/minikv-light-lasting-tests), [timeline](https://github.com/radumarias/minikv-light-lasting-tests/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q) |
| Full method | the same, high | $183.38 | 17 h 13 min | 35.5 points | 3.53 | [minikv-full](https://github.com/radumarias/minikv-full), [timeline](https://github.com/radumarias/minikv-full/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/9bV9phY1TaCnZrGiyK7ts3) |

A lower number of points is better. Each way was built once, so small differences say nothing. [The whole comparison](https://claude.ai/artifact/UhTD2yvjgFX9G8NkAQW9pH) has the details. The full method was developed in [machined](https://github.com/radumarias/machined). The pages and the comparison open for others only once their owner has shared them. Everybody who can read the repos can read the timelines.

## Which model and effort

| Who | What it did | Sessions | Model | Effort |
|---|---|---|---|---|
| Coding agent | asked the questions, built and tested | 5, one for each step | the same in all sessions | high |
| Reviewer | reviewed each change | 5, one for each step | the same in all sessions | high |
| The person, played by an AI | wrote the answers and approvals, for all four ways | 5, one for each step | the same in all sessions | high |
| Leading session | ran the final checks, repeated and sorted the mistakes, gave the points, wrote this page | 1 | the same in all sessions | high |
| Its helpers | wrote the final checks, attacked the programs, judged the code (two judges), read the records | started inside the leading session | not recorded | not recorded |

This comes from the record of each session, read on December 31, 2026. All of them were started with one and the same model and are still set to it, and all are set to high effort. The single messages don't say which effort they had. The name of the model isn't given here.

Helpers are agents that the leading session started inside itself. Their own records name neither a model nor an effort, so it says "not recorded".

## Try it

You need Linux and Rust.

```
cargo build --release
target/release/minikv shop put milk 2     # ok 1
target/release/minikv shop get milk       # 2
```

[INTERFACE.md](INTERFACE.md) has all commands. `scripts/check.sh` runs the checks.

## What is where

* `src/` is the program, and `tests/` are its tests. `testkit/` is the simulated disk, and `fuzz/` holds the targets for fuzzing.
* `issues/` holds each request with the questions, the answers and what was chosen.
* `AGENTS.md` is the way of working in one page.

License: [Apache 2.0](LICENSE)
