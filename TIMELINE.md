# Timeline: minikv, built in the light way with lasting tests

Like the light way: questions first, own tests, and one review by a second AI. The project also keeps random tests, fuzzing and simulated power cuts. Each change has to pass them and add to them.

It has the fewest weak spots of the four ways, less than half of those left by working without a method. It cost a little more than three times as much.

There is also [a page with a moving diagram](https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q). The other three versions and the comparison are in the [README](README.md).

> **An AI played the person here.** Nobody real wrote the requests, the answers or the approvals. The mistakes that got through are still in the program, on purpose. Don't keep real data in it.

## How it was built

1. Questions first, then the code with its own tests, then a review by another agent, as in the light way.
2. Random tests, fuzzing and a simulated disk and network stay in the project. They look for rules that break: lost writes, old answers, two winners.
3. Each change adds to them. The agent also plants mistakes on purpose, to see whether the tests notice.

```mermaid
flowchart TB
  ask["The user<br/>writes a request"]
  questions["Coding agent<br/>asks what is open"]
  answers["The user<br/>answers"]
  build["Coding agent<br/>builds and tests it"]
  lasting["Lasting tests<br/>random, fuzzing, power cuts"]
  review["Reviewing agent<br/>reads and tries it"]
  done["Finished<br/>the tests stay"]
  ask --> questions
  questions --> answers
  answers --> build
  build --> lasting
  lasting -.->|red| build
  lasting -->|green| review
  review -.->|a mistake| build
  review -->|nothing left| done
  classDef person fill:#ffdca8,stroke:#a85a00,color:#1b222c
  classDef coder fill:#c9e0fb,stroke:#1f5fae,color:#1b222c
  classDef other fill:#e4d5f8,stroke:#7340b0,color:#1b222c
  classDef auto fill:#dde2e8,stroke:#5d6875,color:#1b222c
  class ask,answers person
  class questions,build coder
  class review other
  class lasting,done auto
```

Orange is the person, played by an AI, blue is the coding agent, purple is another agent, which doesn't write the code, gray is automatic.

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

## The requests, one after the other

55 commits on December 29 and 30, 2026, times in UTC. 17 mistakes were found while it was built (F). 14 weak spots got through (W). None of them was planted. The points say how bad a weak spot is: 10 for data that is lost without a word, 6 for a wrong answer, 3 for being stuck, 1 for an annoyance, and half or less when it needs a rare moment.

### 1. The store

Keep keys and values on the disk: put, get, delete, list and load, with `ok` only when the data is safe. [The request in full](issues/0001-store.md).

From 23:06 to 23:37, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/ef959a4...b43d59e).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F1, A write that was already visible could vanish.** A random test ran on a simulated disk. After a failed write to the disk, a change that `get` had shown was gone at the next power cut. Found by the lasting random tests, changed in [`d50c867`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d50c867).
* **F2, A waiting `load` could miss a write.** A killed `put` had left its data whole. A `load` that was waiting didn't see it. Found by the review, changed in [`692ed0d`](https://github.com/radumarias/minikv-light-lasting-tests/commit/692ed0d).
* **F3, Reading the output could block the program.** It printed while it held the lock. So whoever read the output couldn't use the same store meanwhile. Found by the review, changed in [`692ed0d`](https://github.com/radumarias/minikv-light-lasting-tests/commit/692ed0d).

**Got through, and still in it**

* **W1, "Not made", though it was** (3 points). After two failed calls to the disk in a row, the program says that a change was not made. It was made.
* **W2, A restored folder isn't made safe** (2.5 points). If somebody has just put the folder back from a copy, the program says `ok` without making the folder itself safe. A power cut at that moment can take confirmed data away. Seen in the calls to the system, not in a real power cut.
* **W3, A write waits behind many readers** (1.5 points). With four or more programs that read without a pause, a `put` waits very long.

<details><summary>9 commits</summary>

* 23:06 [`e05b869`](https://github.com/radumarias/minikv-light-lasting-tests/commit/e05b869) The store and its commands
* 23:06 [`2585118`](https://github.com/radumarias/minikv-light-lasting-tests/commit/2585118) Tests: the real program, and a simulated disk that stops and fails
* 23:06 [`ee451a5`](https://github.com/radumarias/minikv-light-lasting-tests/commit/ee451a5) Fuzz targets for the input of load and for the data file
* 23:12 [`d50c867`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d50c867) Keep a whole group also if the next one was cut off behind it
* 23:12 [`442929f`](https://github.com/radumarias/minikv-light-lasting-tests/commit/442929f) The issue: questions, answers and later choices
* 23:14 [`fa900b2`](https://github.com/radumarias/minikv-light-lasting-tests/commit/fa900b2) How long the checks took
* 23:26 [`692ed0d`](https://github.com/radumarias/minikv-light-lasting-tests/commit/692ed0d) After the review: print without the lock, keep what a stopped writer left
* 23:29 [`e72702a`](https://github.com/radumarias/minikv-light-lasting-tests/commit/e72702a) Ask strace whether it works before the sync test relies on it; check times
* 23:37 [`b43d59e`](https://github.com/radumarias/minikv-light-lasting-tests/commit/b43d59e) compact by a second user leaves the file to the shared group; a test for compact in a waiting load

</details>

### 2. Keys that end

A key can get a time in seconds. After that it is gone by itself. [The request in full](issues/0002-ends.md).

From 00:30 to 00:46, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/b43d59e...34a2e34).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F4, A wrong answer was built in.** The user had given a wrong answer. The agent and the reviewer both took it for right. The user noticed it and corrected it. Found by the user, who corrected an answer, changed in [`789dfc3`](https://github.com/radumarias/minikv-light-lasting-tests/commit/789dfc3).

<details><summary>5 commits</summary>

* 00:30 [`ccbe0cd`](https://github.com/radumarias/minikv-light-lasting-tests/commit/ccbe0cd) Request 2 as the user wrote it: keys that end by themselves
* 00:38 [`d9e0a63`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d9e0a63) Keys that end by themselves, with tests on a clock that can be set
* 00:38 [`d4ee21f`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d4ee21f) check.sh: run the fuzz targets side by side
* 00:38 [`a1532db`](https://github.com/radumarias/minikv-light-lasting-tests/commit/a1532db) Issue 2: questions, answers and later choices; check times
* 00:46 [`34a2e34`](https://github.com/radumarias/minikv-light-lasting-tests/commit/34a2e34) From the review: a limit for waiting in a test, and a key with a time at every moment to stop

</details>

### 3. All or nothing

`batch` makes many changes at once, all of them or none. [The request in full](issues/0003-batch.md).

From 00:47 to 01:02, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/34a2e34...d3be734).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F5, A test that failed by chance.** A list without changes left the test in a state that it didn't expect. Found by the review, changed in [`d3be734`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d3be734).

<details><summary>5 commits</summary>

* 00:47 [`012668e`](https://github.com/radumarias/minikv-light-lasting-tests/commit/012668e) Request 3 as the user wrote it: batch
* 00:48 [`789dfc3`](https://github.com/radumarias/minikv-light-lasting-tests/commit/789dfc3) In load, only digits behind ttl are a time: the user corrected answer 3 of request 2
* 00:55 [`847c5ad`](https://github.com/radumarias/minikv-light-lasting-tests/commit/847c5ad) batch: all lines at once, or none of them
* 00:55 [`f56a3f7`](https://github.com/radumarias/minikv-light-lasting-tests/commit/f56a3f7) Issue 3: questions, answers and later choices; check times
* 01:02 [`d3be734`](https://github.com/radumarias/minikv-light-lasting-tests/commit/d3be734) From the review: a store for the damage tests always ends with a change; a big batch is one group

</details>

### 4. Files that stay small

The program makes its files small by itself. [The request in full](issues/0004-tidy.md).

From 01:06 to 01:21, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/d3be734...eb5f13d).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

The review found nothing that had to change. Making a big store small took longer than the user had been told.

**Got through, and still in it**

* **W4, Not enough room for a big write** (1.5 points). When the store's own data takes a good part of the disk, about a quarter to a half, old data fills the rest. Then no big write and no `compact` works. Small writes still do.
* **W5, The owner is locked out** (1.5 points). When a write of somebody else makes the file small, the owner or a person with special rights can't use the store any more.
* **W6, A small write fills the disk for a moment** (0.5 points). On a rather full disk, each small `put` can take all the room for a moment, and writes of other programs fail.
* **W7, A link is replaced by a file** (0.5 points). If the data file is a link to another place, the program puts an ordinary file there without asking.
* **W8, Keys made on purpose slow it down** (0.5 points). Somebody can make keys that share one checksum. Then every write rewrites the whole store.

<details><summary>3 commits</summary>

* 01:06 [`f01ddf2`](https://github.com/radumarias/minikv-light-lasting-tests/commit/f01ddf2) Request 4 as the user wrote it: the files stay small by themselves
* 01:21 [`4f38575`](https://github.com/radumarias/minikv-light-lasting-tests/commit/4f38575) The store makes its file small by itself after a change
* 01:21 [`eb5f13d`](https://github.com/radumarias/minikv-light-lasting-tests/commit/eb5f13d) Issue 4: questions, answers and later choices; check times

</details>

### 5. Several computers

Three or more computers, called nodes, hold the same data and go on when one of them breaks. [The request in full](issues/0005-nodes.md).

From 04:17 to 08:09, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/eb5f13d...24aa757).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F6, What a killed node left wasn't safe.** It told the others about writes that its own disk could still lose. After a kill and then a power cut, confirmed data was gone. Found by the lasting random tests, changed in [`98f23c0`](https://github.com/radumarias/minikv-light-lasting-tests/commit/98f23c0).
* **F7, A list of nodes that was changed.** The agent asked what a different list means. The answer was that it is an error. Found by the questions before the code, changed in [`f595f84`](https://github.com/radumarias/minikv-light-lasting-tests/commit/f595f84).
* **F8, Slow disks stopped the group.** When each write to the disk took 0.7 seconds, clients got little more than `retry` for up to 30 seconds. Found by the review, changed in [`ec374f7`](https://github.com/radumarias/minikv-light-lasting-tests/commit/ec374f7).
* **F9, Big values filled the network.** 50 clients with values of 1 MB, and nothing got done. Found by the review, changed in [`ec374f7`](https://github.com/radumarias/minikv-light-lasting-tests/commit/ec374f7).
* **F10, A leader kept its job and did nothing.** Between 1.8 and 2.2 seconds for each write to the disk, the leading node refused what others passed on. Found by the review, changed in [`3323b4e`](https://github.com/radumarias/minikv-light-lasting-tests/commit/3323b4e).
* **F11, The fix made a new mistake.** With one node off and a slow disk at another, nobody was chosen to lead. Half of this came from the fix before it. Found by the review, changed in [`bffc5bf`](https://github.com/radumarias/minikv-light-lasting-tests/commit/bffc5bf).

**Got through, and still in it**

* **W9, 260 clients that never read** (1.5 points). About 260 connections that ask and don't read the answers stop all three nodes.
* **W10, A long pause when a node comes back** (1.5 points). A node missed 300 MB and comes back. If the leading node dies right then, the group gives no answer for 34 seconds. 10 are allowed.
* **W11, Slow disks stop the group** (1.5 points). When every disk is slow, the group stops. Here that begins at about 1.5 to 2.5 seconds for each write to the disk. It holds out longer than the other ways.

<details><summary>13 commits</summary>

* 04:17 [`e7dff49`](https://github.com/radumarias/minikv-light-lasting-tests/commit/e7dff49) Request 5 as the user wrote it: the store on several computers
* 04:35 [`717999f`](https://github.com/radumarias/minikv-light-lasting-tests/commit/717999f) Nodes: a group of computers that agree on one list of writes, with a simulated group for the tests
* 04:45 [`98f23c0`](https://github.com/radumarias/minikv-light-lasting-tests/commit/98f23c0) Nodes: tests with real programs, with the node's file on a failing disk, and four fuzz targets; what a stopped node left is safe before others hear of it
* 04:59 [`f595f84`](https://github.com/radumarias/minikv-light-lasting-tests/commit/f595f84) Nodes: tests for what may never be settled or come late, two lost folders; the issue with answers and later choices
* 05:05 [`95215db`](https://github.com/radumarias/minikv-light-lasting-tests/commit/95215db) A leader that waits for its disk stays the leader for a while; check.sh runs the tests with nodes beside others; check times
* 06:33 [`ec374f7`](https://github.com/radumarias/minikv-light-lasting-tests/commit/ec374f7) Nodes: slow disks and much work make no retry
* 06:33 [`5794db5`](https://github.com/radumarias/minikv-light-lasting-tests/commit/5794db5) Tests: a checksum that happens to look like the key is no mistake
* 06:33 [`34b5c9d`](https://github.com/radumarias/minikv-light-lasting-tests/commit/34b5c9d) Nodes: what was chosen after the first review; check times
* 06:41 [`cd3e493`](https://github.com/radumarias/minikv-light-lasting-tests/commit/cd3e493) Nodes: nothing is passed on to a leader that has been silent for a while
* 07:22 [`3323b4e`](https://github.com/radumarias/minikv-light-lasting-tests/commit/3323b4e) Nodes: a leader with a very slow disk gives its place to a quicker node
* 07:22 [`3b4ca69`](https://github.com/radumarias/minikv-light-lasting-tests/commit/3b4ca69) Nodes: what was chosen after the second review; check times
* 08:09 [`bffc5bf`](https://github.com/radumarias/minikv-light-lasting-tests/commit/bffc5bf) Nodes: a slow node that is needed is waited for
* 08:09 [`24aa757`](https://github.com/radumarias/minikv-light-lasting-tests/commit/24aa757) Nodes: what was chosen after the third review; check times

</details>

### 6. Swap

Change a value only if nobody was faster. Among many who try, one wins. [The request in full](issues/0006-swap.md).

From 09:10 to 09:46, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/24aa757...eaa5046).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F12, Memory grew with every new key.** After one single `swap`, the leading node needed more and more memory, 197 MB instead of 4 MB after two million keys. After days it would have been stopped. Found by the review, changed in [`eaa5046`](https://github.com/radumarias/minikv-light-lasting-tests/commit/eaa5046).
* **F13, `retry`, then an old value, then done after all.** A `get` right after a `retry` could show the old value, and then the `swap` was carried out. Somebody could take a wrong decision. Found by the review, changed in [`eaa5046`](https://github.com/radumarias/minikv-light-lasting-tests/commit/eaa5046).

**Got through, and still in it**

* **W12, Many swaps on a slow disk stop the group** (1.5 points). 50 clients send 1,000 `swap` lines each on a very slow disk. Everybody gets nothing but `retry` for 13 seconds. (Simulated disk.)

<details><summary>4 commits</summary>

* 09:10 [`c702903`](https://github.com/radumarias/minikv-light-lasting-tests/commit/c702903) Request 6 as the user wrote it: swap
* 09:17 [`6113096`](https://github.com/radumarias/minikv-light-lasting-tests/commit/6113096) swap: puts a new value in place of the old one, in a store and on nodes
* 09:19 [`9e7d1a4`](https://github.com/radumarias/minikv-light-lasting-tests/commit/9e7d1a4) Check times
* 09:46 [`eaa5046`](https://github.com/radumarias/minikv-light-lasting-tests/commit/eaa5046) swap, from the review: forget settled keys at once; a get shows whether a write with retry was done; tests for both

</details>

### 7. Keys that end, on nodes too

All nodes agree on when a key has ended, also when their clocks don't. [The request in full](issues/0007-ends-on-nodes.md).

From 10:03 to 10:37, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/eaa5046...a8cbe99).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F14, A case that random tests rarely meet.** A key ends before its own `put` is settled. The program was right. Now a test of its own looks at it. Found by the review, changed in [`a8cbe99`](https://github.com/radumarias/minikv-light-lasting-tests/commit/a8cbe99).

<details><summary>4 commits</summary>

* 10:03 [`891d659`](https://github.com/radumarias/minikv-light-lasting-tests/commit/891d659) Request 7 as the user wrote it: keys that end, on nodes too
* 10:14 [`594cd8a`](https://github.com/radumarias/minikv-light-lasting-tests/commit/594cd8a) Keys that end, on nodes too: the leader gives them their end and takes them away in the list
* 10:18 [`245005b`](https://github.com/radumarias/minikv-light-lasting-tests/commit/245005b) Check times
* 10:37 [`a8cbe99`](https://github.com/radumarias/minikv-light-lasting-tests/commit/a8cbe99) From the review: a test for a key that ends before its put is settled; check times

</details>

### 8. Repair

Bring back a damaged store up to the first damage, and say what is lost. [The request in full](issues/0008-repair.md).

From 14:04 to 14:30, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/a8cbe99...45ae49b).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F15, A mistyped folder, and a disk that fails.** Two answers changed the plan. `repair` without a store there is an error, and a disk that can't be read isn't taken for a damaged file. Found by the questions before the code, changed in [`9e91f8c`](https://github.com/radumarias/minikv-light-lasting-tests/commit/9e91f8c).
* **F16, A small store stayed unusable.** If the first part of the file of a small store was damaged, `repair` refused for ever. Found by the review, changed in [`de8eaeb`](https://github.com/radumarias/minikv-light-lasting-tests/commit/de8eaeb).

**Got through, and still in it**

* **W13, Old stores get less back** (1.5 points). One damaged byte among 1,000 loaded lines, in a store that the version before had written: `repair` goes back to before the whole `load`. The way without a method keeps all 778 writes before the damage.
* **W14, The damaged note isn't kept** (0.5 points). When the data and the small note beside it are both damaged, `repair` doesn't keep the damaged note.

<details><summary>4 commits</summary>

* 14:04 [`c694562`](https://github.com/radumarias/minikv-light-lasting-tests/commit/c694562) Request 8 as the user wrote it: repair
* 14:15 [`9e91f8c`](https://github.com/radumarias/minikv-light-lasting-tests/commit/9e91f8c) repair: keeps every write before the damage and puts the damaged file aside; load marks its lines as writes of their own
* 14:27 [`de8eaeb`](https://github.com/radumarias/minikv-light-lasting-tests/commit/de8eaeb) From the review: a store of single writes needs no first sector; a lost file sends nobody to repair; tests that notice lost marks and names that aren't safe
* 14:30 [`45ae49b`](https://github.com/radumarias/minikv-light-lasting-tests/commit/45ae49b) Check times

</details>

### 9. Backup

Make a whole copy of a store in a new folder, or none. [The request in full](issues/0009-backup.md).

From 14:34 to 14:52, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/45ae49b...022142b).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F17, The new random test was wrong.** It failed in 5 of 6 runs, and the agent had been lucky once. The program was right. Found by the review, changed in [`022142b`](https://github.com/radumarias/minikv-light-lasting-tests/commit/022142b).

<details><summary>3 commits</summary>

* 14:34 [`8e10eed`](https://github.com/radumarias/minikv-light-lasting-tests/commit/8e10eed) Request 9 as the user wrote it: backup
* 14:40 [`dbd7587`](https://github.com/radumarias/minikv-light-lasting-tests/commit/dbd7587) backup: a whole copy in a new folder, or none
* 14:52 [`022142b`](https://github.com/radumarias/minikv-light-lasting-tests/commit/022142b) From the review: ends in the tests of a node's file begin at 1; tests for the last moment and the rights of a backup; check times

</details>

### 10. Count

Say how many keys there are, all of them or those that start alike. [The request in full](issues/0010-count.md).

From 14:55 to 14:58, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/022142b...6c5898b).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

The review found nothing.

<details><summary>2 commits</summary>

* 14:55 [`4d92bdf`](https://github.com/radumarias/minikv-light-lasting-tests/commit/4d92bdf) Request 10 as the user wrote it: count
* 14:58 [`6c5898b`](https://github.com/radumarias/minikv-light-lasting-tests/commit/6c5898b) count: how many keys there are, or start with some bytes

</details>

### 11. A long list in parts

Read a long list piece by piece. [The request in full](issues/0011-page.md).

From 15:02 to 15:05, [all changes at once](https://github.com/radumarias/minikv-light-lasting-tests/compare/6c5898b...dc58dd0).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

The review found nothing.

<details><summary>2 commits</summary>

* 15:02 [`a9c7429`](https://github.com/radumarias/minikv-light-lasting-tests/commit/a9c7429) Request 11 as the user wrote it: a long list in parts
* 15:05 [`dc58dd0`](https://github.com/radumarias/minikv-light-lasting-tests/commit/dc58dd0) scan in parts: after a key, and at most so many

</details>

## What it cost

Cost and time are measured for each step. The cost is at list price. Waiting for the user isn't counted, and neither is the AI that played the user.

| Step | Model and effort | AI | Time the AI worked | Tests and checks | From request to finished | New weak spots | Clean code | Lines of program / tests |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **1. The store:** put, get, delete, scan, load and compact on one computer | the same, high | $11.30 | 20 min | 24 min | 44 min | 7 points | 4.12 | 1,165 / 1,771 |
| **2. Three changes:** keys that end by themselves, many writes at once or none, and files that stay small | the same, high | $14.05 | 22 min | 46 min | 68 min | 4.5 points | 4.00 | 1,441 / 2,625 |
| **3. Several computers:** three or more nodes with the same data, which go on when one breaks | the same, high | $43.68 | 74 min | 3 h 14 min | 4 h 18 min | 4.5 points | 3.54 | 4,842 / 5,765 |
| **4. Two changes:** change a value only if nobody was faster, and keys that end on all nodes | the same, high | $17.81 | 26 min | 64 min | 1 h 31 min | 1.5 points | 3.46 | 5,218 / 6,785 |
| **5. Four changes:** repair a damaged store, make a copy, count, and read a long list in parts | the same, high | $16.47 | 24 min | 48 min | 73 min | 2 points | 3.62 | 5,861 / 8,310 |
| **All together** | | **$103.31** | 2 h 46 min | 6 h 16 min | **8 h 53 min** | **19.5 points** | 3.75 | |

## What this doesn't show

* Each way was built once. A few points or a few tenths between two of them say nothing.
* One and the same model, at high effort, built, reviewed, played the user and sorted the mistakes. It can miss the same things everywhere. For the attacker and the judges neither is recorded.
* The attacker and the judges didn't know which way had made what. The one that sorted the mistakes and gave the points did.
* Where it says "simulated", a simulated disk showed the mistake. No real computer lost its power.
* The list holds what was found. There can be more.
