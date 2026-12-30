# 3. All or nothing

What the user wrote:

> Sometimes several changes belong together, for example when I move a customer from one list to another. `minikv <dir> batch` reads them from stdin, one on each line, written like the lines for `load` (but not `compact`), and makes all of them at once. Whatever goes wrong, a crash too, afterwards either all of them are there or none. When they are safe it prints one line, `ok N`. If something is wrong with one of the lines, nothing is changed. For example, `printf 'del old:7\nput new:7 anna\n' | minikv mydir batch` moves customer 7, and nobody ever finds them in both lists or in none.

`INTERFACE.md` has a new version with this in it.

# Questions and answers before the code

1. **The program that writes the lines breaks off in the middle** (`my-script | minikv dir batch`, and the script crashes). `batch` can't tell that from a normal end, so it would carry out the lines that came, and a last line without a line break too, as `load` does; you would have to write the lines to a file first and call `batch` only when the script went well. The other choice: a last line without a line break is refused with exit code 2 and nothing is changed, which notices some of these cases (a line cut in two), but also refuses good files that end that way.
2. **No lines at all.** I would change nothing, print `ok N` with the N from before, and end with 0, because nothing to do is no mistake. The other choice: exit code 2, so that you notice a script that gave nothing.
3. **How N counts.** Each line counts as one write, as in `load`: after `ok 10`, a batch of three lines prints `ok 13`. The other choice: a batch counts as one write, however many lines it has, and prints `ok 11`.
4. **The same key in more than one line.** The lines count in their order, so the last one for a key wins, and `del a` followed by `put a 1` leaves `a` with 1. The other choice: a key that comes twice is a mistake, and the batch is refused with exit code 2.
5. **How big a batch may be.** I would take up to 100,000,000 bytes of input, as many lines as that holds, and refuse more with exit code 2 before anything is changed; it is all held in memory until stdin has ended. The other choice: no limit, and a much too big batch ends when the computer has no memory left (also without a change).
6. **While `batch` waits for the end of its lines,** others can read and change the store, and the batch then goes on top of what they did. So if you make the lines from a `scan`, a change somebody else made meanwhile can be overwritten. The other choice: nobody else can use the store from the start of `batch` to its end, but then a pipe like `minikv dir scan | ... | minikv dir batch` could wait for itself for ever.

The answers (an AI plays the user and wrote them):

First a correction to my answer 3 on request 2, where I said too much: in `load` only digits that aren't allowed, 0 or more than 1000000000, make a wrong line. `put a 1 ttl 5s` has no time and stores `1 ttl 5s`, as `INTERFACE.md` says. As a command it's typed wrong, 2. If you built it differently because of me, please put it right.

1. The end of the input is the end, and a last line without a line break counts. If the program that writes the lines dies in between, I can't expect you to notice.
2. Yes, `ok` with the last number, and nothing changes.
3. One number for the whole batch or one for each line, I don't care. Do it as you say.
4. As in `load`, the later one counts.
5. Fine. More than what is promised is nice but not needed; too big is a clear error and 2, never a part of it.
6. Fine. While it waits for its lines nothing is changed yet, and other commands may work meanwhile.

# What was chosen later

* **The correction** is built, and stands in `0002-ends.md` too.
* **How it works.** A batch is written as one group of the data file. A group counts only when it is whole, so a stop, a power cut or a full disk leaves all of it or nothing. The file format is the same as before.
* **The limits.** At most 1,000,000 lines and 100,000,000 bytes of input. The limit on the lines came later, because very many tiny lines would need far more memory than their bytes. A batch at these limits took about 200 MB of memory here.
* **Before the end of stdin** nothing is touched: no folder is made and nobody waits. So a wrong line ends with 2 also if the store is damaged, and the damage is told only by a batch that is right.
* **A wrong line** ends the batch at once, without reading the rest. The message says which line it is.
* **No lines.** The folder of the store is made as for `load`, if it isn't there. Since `ok N` also promises that write N is safe, `batch` makes sure of that, even if it was left by a program that was killed.
* **All `ttl` of one batch** start at the same moment.
* **Nobody finds a half batch,** but somebody who asks with two commands can ask once before and once after it: `get new:7`, then the batch, then `get old:7` finds nothing twice. One `scan` always shows one moment.
* **If it is killed before `ok`** the batch may be there or not, always whole. The next `ok N` shows it, since each line raises N by one.
