# 8. Repair

What the user wrote:

> When a store is damaged, every command refuses to work, and I'm stuck. I want `minikv <dir> repair`. It keeps every write up to the first one that can't be read any more, and after that the store works again. It prints `ok N`, where N is the last write that it kept. It must never destroy anything: the damaged files stay in the folder, under other names. On a store that is fine it changes nothing and prints `ok` with the last number too. For example, ten writes, and then the seventh gets damaged on the disk: `repair` prints `ok 6`, and `get` and `put` work again.

# Questions and answers before the code

1. **Stores from before: lines that `load` wrote together.** `load` writes lines that have already arrived in one go, up to 100,000 of them, and in the files so far that looks exactly like a `batch`. If the damage is inside such a piece of an old file, I would treat it as a `batch`, all or nothing, so `repair` goes back to the write before the whole piece, although each of its lines had its own `ok`. From this version on, `load` marks its lines, and `repair` can go back to any single one of them. The other choice: cut such an old piece at the damaged line, which saves more lines of a `load`, but could leave half of a `batch`.
2. **When the disk itself can't read a part of the file** ("Input/output error", a bad sector). I would treat that like damaged bytes: everything before that place is kept, and the file stays under its other name, so another program can still try to read it. The other choice: `repair` ends with 3 as long as the disk gives such errors, because now and then they go away by themselves, but then you stay stuck if they don't.
3. **The names, and the room on the disk.** The damaged file is called `minikv.data.damaged-1`, the next one `-2` and so on. The program never deletes them, so they take up room until you do. `repair` also needs free room for a second copy of what it keeps; without it, it ends with 3 and changes nothing. The other choice: it keeps only the damaged file of the last repair and deletes the one before.
4. **What it says besides `ok N`.** When it really repaired something, I would write one line to stderr as well, with exit code 0: under which name the damaged file is now, and which writes are lost, if the file still tells. The other choice: only `ok N` and nothing else, so you compare N yourself and look into the folder.
5. **A folder without a store** (it is missing or empty, perhaps a typing mistake). `ok 0`, and nothing is made, because `get` and `scan` also treat it as an empty store. The other choice: exit code 3, so that you notice the wrong name.
6. **A second file from a stopped `compact`.** If the power failed while the store was making itself small, a complete new file can lie beside the damaged one. If it has more writes than the damaged one can still give, I would use it, so that `repair` can say `ok 10` although the seventh write is damaged in the old file. The other choice: go only by the damaged file and say `ok 6`; the other file is kept too.

The answers (an AI plays the user and wrote them):

1. Do it as you say: a `batch` is kept wholly or not at all, never a half of it, and I'd rather have the good writes before it than guesses. A line on stderr that says what was lost is nice.
2. The other choice: if the disk itself fails, an error with exit code 3, and leave everything as it was.
3. As you say, `minikv.data.damaged-1` and so on, and I delete them myself. A second repair never overwrites what the first one put away, no other command touches these files, and without enough room it's 3 and all as before.
4. As you say: only `ok N` on stdout, and a line on stderr that says what was lost is nice.
5. The other choice: exit code 3, for no folder and for a folder without a store, and make nothing.
6. As you say, use it if that file is whole and undamaged: when all writes are there, keep them all. If there is any doubt about it, only the good writes from the damaged file, no guesses.

# What was chosen later

* **What "the first write that can't be read" is.** `repair` reads the file from its start and stops at the first write with a wrong byte in it, in its key, its value or its checksum. What comes behind that is not used, even if it looks right, because the checksum of each write goes on from the ones before it. If only the parts of the file are damaged that say how far it goes, no write is lost, and `repair` keeps them all.
* **A single line of `load`.** From now on, `load` marks each of its lines as a write of its own, and writes all of them into the file, also those that a later line replaces. So `repair` can go back to each single one. For that, `load` writes less together in a small store, about half a megabyte at a time, and the folder stays as small as before. The program from before this request calls a file with such lines damaged, and changes nothing. Files from before are read as they are; what `load` or `batch` wrote together there is kept as a whole or not at all, as in answer 1.
* **Nothing before `compact`.** After a `compact`, also one that the store did by itself, the file only knows the store as it was then, and what came later. If that first part is damaged, `repair` ends with 3. If there never was a `compact` and the very first write is damaged, `repair` gives an empty store and says `ok 0`. In a store with a `batch` or several lines of `load` it can't always tell whether there was a `compact`, if the damage begins right at the start of that part. Then it ends with 3.
* **In which order.** The damaged file gets its second name first, then the new file is written, safe and checked, and then it takes the place of the damaged one in one step. Until that step every command still says that the store is damaged, and `repair` can be called again; it doesn't put the same file away twice. If something fails before that step, what was begun is taken back. Where a disk can't give a file two names, `repair` makes a copy instead and needs room for that too.
* **The second file from a stopped `compact`** counts if it is whole and has the number of the last write, and if the damaged file still says for sure which number that is. Otherwise it stays in the folder as `minikv.data.new.damaged-1`.
* **When the disk fails** ("Input/output error") anywhere in the file, also behind the damage, `repair` ends with 3 and changes nothing.
* **On stderr** there is one line after a repair: what was wrong, which writes were lost, and the new name of the damaged file. If the part of the file is damaged that says how many writes there were, the line says that too.
* **Keys with a time** end at the same moment as before. A key that was deleted, replaced or had not ended yet at write N is there again with its value of that time.
* **The message of a damaged store** now names `repair`, next to the backup. If the file `minikv.data` is missing, only a backup helps, and `repair` says so too.
* **How long it takes.** With 200 MB under a second here. It needs free room for the part that it keeps.
* **The tests.** In `tests/repair.rs` and the fuzz target `repair`, a store remembers every moment, gets random damage, and has to come back exactly as it was at the last moment before it, also after a stop at any step, a full disk or a power cut.
