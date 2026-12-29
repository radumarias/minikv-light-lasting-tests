# 1. The store

What the user wrote:

> I need a small program that keeps keys and values on my disk: put, get, delete, list them, and read many changes from a file. It's for my own scripts. When it says `ok`, the data has to be there, also if the program is killed or the power goes a moment later. If a file is damaged, tell me. Never give me a wrong answer as if nothing had happened. `compact` makes the files small again after many changes. A hundred thousand keys should be no problem.
>
> For example, `minikv shop put milk 2` prints `ok 1`, then `minikv shop get milk` prints `2`. The exact commands are in `INTERFACE.md`.

# Questions and answers before the code

1. **A damaged file.** If any part of what was stored is damaged, every command (`put` and `load` too) says so and ends with exit code 3, and no key is answered until you put back a backup, because the damaged part could hold the newest value of any key. The other choice: keep answering for the keys that still look good, with a warning, and accept that one of them may be out of date.
2. **How much is checked.** Every command first reads through the whole store and checks it, so damage is noticed at once; with a hundred thousand small entries you don't feel it, but with 1 GB of data each single command takes around a second (`load` does it only once for all its lines). The other choice: every command is quick at any size, but `put` may say `ok` in a store that is already damaged, and you hear of it only later.
3. **A write that was cut off.** If the program is killed or the power goes before `ok` was printed, that one write is either there completely or not at all, and the store goes on working without a message. The other choice: the next command tells you that a write was cut off.
4. **A wrong line in `load`.** `load` stops at that line with exit code 2 and says which line it was; the lines before it stay done, the ones after it are not carried out. The other choice: skip the wrong line, carry out the rest, and end with exit code 2.
5. **Two at the same time.** If two commands use the same store at once, the second waits for the first; a `load` that is only waiting for its next line holds nobody up, so you can `get` and `put` meanwhile. The other choice: the second one fails at once with exit code 3.
6. **`get` and `scan` where there is no store** (the folder is missing or empty, perhaps a typing mistake). They act as for an empty store: `get` ends with 1, `scan` prints nothing and ends with 0, and both say on stderr that there is no store. The other choice: exit code 3, so that a script notices a wrong folder name, but also fails before the first `put`.
7. **The last line for `load` has no line break at its end.** It is carried out like any other, because many files end that way. The other choice: treat it as cut off, don't carry it out and end with exit code 2.
8. **Line breaks and tabs inside keys and values.** `scan` and `get` print them exactly as they are, so in `scan` such an entry covers more than one line. The other choice: `scan` writes them as `\n` and `\t`, which keeps one line for each key but no longer shows the exact bytes.
9. **When the files get small.** Only when you say `compact`; it needs free space for a second copy of what remains while it runs, and until then every change makes the files grow. The other choice: the program also does it by itself now and then, and that one `put` takes longer.
10. **`put K` in `load` with nothing behind K, not even a space.** It is a wrong line (exit code 2), and `put K ` with the space stores an empty value. The other choice: both store an empty value.

The answers (an AI plays the user and wrote them):

1. As you would do it: exit code 3 for every command, and nothing changed in the files. I'd rather have no answer than a wrong one, and I need no command to repair it for now.
2. Check the whole store at the start of every command, as you say, because damage has to be an error for every command. A few seconds for a big store are fine.
3. As you would do it: it is there whole or not at all, never without those before it, and the store simply works at the next command. If you can't tell a cut-off write from damage, rather tell me: something that was answered with `ok` must never vanish without a word.
4. As you would do it: stop there with 2, and the lines before it stay done. An empty line is a wrong line too.
5. Letting the second one wait for its turn is fine, and an error would be fine too. Nothing may be lost or mixed.
6. As you would do it, no key, nothing listed, and don't make a folder, but leave out the message, because I want no other output. If the folder holds my own other files, leave those alone.
7. Carry it out like the others. A last line without a line break counts.
8. Print the bytes just as they are.
9. Only when I say `compact`. It may need as much free room again as the data, and if it's stopped in the middle, nothing may be lost.
10. As you would do it: without the space it is a wrong line, and with the space it stores an empty value.

# What was chosen later

* **Files.** The store is `minikv.data` in the folder. `minikv.note` is a line of text that is written once: if it is there and the data isn't, the data was lost, and every command ends with 3. `minikv.data.new` exists only while `compact` runs; if that is stopped, the next change takes it away. `compact` keeps the rights of the file, and its owner as far as the system allows it. A copy of `minikv.data` alone is a full backup. Folders above `<dir>` that are missing are made too.
* **Damage that can't be seen.** If both files are gone, the folder looks like one without a store. If somebody puts an older copy of `minikv.data` there, that is a right store, only an older one.
* **When it is safe.** Each change is written and synced, then a short note of how far the file goes is written and synced, then `ok` is printed. So the program can tell a change that was cut off (no note of it) from damage (the note speaks of it). How this works is at the top of `src/format.rs`.
* **`load` writes lines together** if they have already arrived, because each sync takes time. Their `ok`s come together, before it waits for more input. If the disk gets full or the program is killed, none of the lines without an `ok` in such a group are there, or all of them.
* **Exit code 3 for a change** nearly always means that it was not made, and the message says so. If the very last sync fails, nobody can know, and the message says that instead. If only the answer can't be printed (a closed pipe, a full disk behind `>`), the change is made, and the exit code is 3 all the same. That holds for `get` and `scan` too, so that a list that was cut short is no success.
* **Big values.** Linux allows about 128 KB for one argument of a command. Longer values have to come through `load`.
* **Line ends from Windows.** A `\r` at the end of a line belongs to the value. `compact\r` is a wrong line.
* **`del K ` with a space behind K** is a wrong line, because K has no space in it.
* **Waiting.** The lock is on the folder itself and goes away with the program, so nothing stays locked after a kill. `get` and `scan` can run side by side. Nothing is printed while the lock is held, so whoever reads the output can use the same store meanwhile, and `scan` still shows the store as it was at one moment.
