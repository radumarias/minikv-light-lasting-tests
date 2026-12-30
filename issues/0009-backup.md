# 9. Backup

What the user wrote:

> I want a copy of a store that I can take to another disk. `minikv <dir> backup <folder>` makes it. The copy is a store of its own: it holds exactly what was in the first one at that moment, and every command works on it. If something goes wrong on the way, I must never take a half copy for a good one. It never overwrites anything that is already there. It prints `ok N`, where N is the last write in the copy. For example, after ten writes, `minikv mydir backup /mnt/usb/monday` prints `ok 10`, and `minikv /mnt/usb/monday get k3` prints what mydir has.

# Questions and answers before the code

1. **What comes along.** I would copy only what is in the store at that moment, as after a `compact`: what was replaced, deleted or has ended isn't in the copy at all, so it is as small as it can be, and nobody can find old values in it. But if the copy itself gets damaged later on the other disk, `repair` can seldom save anything in it. The other choice: the copy also has the older writes that are still in the files. It can be about four times as big, and `repair` has more to work with.
2. **The folder above FOLDER is missing**, for example `/mnt/usb` because the disk isn't plugged in. I would end with 3 and make nothing, so that you don't find your backup on the wrong disk. The other choice: make the missing folders too, as `put` does for a new store.
3. **What is left when it is killed or the power fails.** I would write the copy under another name first, `minikv-unfinished-1` beside FOLDER, and give it its real name only when it is whole and safe. If it is killed, that folder stays there, and you delete it yourself, because the program can't know whether another `backup` is still working on it. No command takes it for a good store while the copy in it isn't whole. The other choice: the next `backup` to the same place deletes such leftovers by itself.
4. **Who may read the copy.** The same people as the original, as far as the other disk and the system allow it; where the group can't be kept, the group gets no rights, so that nobody sees more than before. The other choice: only the user who made the copy may read it.
5. **FOLDER inside `<dir>` itself**, like `mydir/monday`. I would refuse that with 3, because `<dir>` must not be changed, and a copy there is lost together with the original. The other choice: allow it.

The answers (an AI plays the user and wrote them):

1. As you say: the copy needn't look like the original inside, and it may be smaller.
2. As you say, exit code 3 and make nothing. An error is fine there.
3. As you say. The next `backup` may also take such a folder away, but only if it is surely an unfinished copy of your own and nobody works on it any more. If there is anything of mine in it, leave it alone.
4. As you say: never more open than the original.
5. Refuse it, as you say, and `<dir>` itself too.

# What was chosen later

* **How it becomes whole at once.** The copy is written into a folder `minikv-unfinished-1` (or the next free number) beside FOLDER. When everything in it is written, checked and safe, the folder gets its real name in one step. If something goes wrong, `backup` takes away what it made and ends with 3. Only a kill or a power cut leaves such a folder there; then you delete it yourself. The next `backup` doesn't touch it, because the program can't be sure that nobody works on it.
* **The last moment.** If the folder has its real name already and only the last wait for the disk fails, the copy stays, the exit code is 3, and the message says that it isn't sure whether it is safe. The same goes for a copy that is made when only `ok` can't be printed.
* **Nobody waits for a backup** longer than for a `scan`: the lock is held only while the store is checked. While the copy is written, others can change and `compact` the store. The copy shows the moment at which the store was checked.
* **What isn't copied:** the files that `repair` has put aside, and anything else in the folder.
* **The rights.** The copy has the owner, the group and the rights of the store, as far as the system allows. If the folders above the store let nobody else through, like a home folder that only you can open, the copy is closed for others too, wherever it is. Whoever owns the copy can always read and write it, also if the store is only for reading. A disk that knows no rights, like many USB sticks, shows the copy to everybody who can use that disk; the program can't change that.
* **A stopped node.** N is the number of the last write that this node knows as settled, counted as in the `ok N` of the group. Keys whose time is over by the clock of this computer aren't in the copy.
* **The tests.** `backup` is killed at each of its calls to the system, and each of them fails once, with the real program. On the simulated disk, random stores are copied with a stop, a failure or a power cut at any step.
