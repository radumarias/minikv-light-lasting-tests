# 7. Keys that end, on nodes too

What the user wrote:

> With a single store I can write `put session anna ttl 1800`, and the key ends by itself after 1800 seconds. A running node answers `error` to that line. From now on a node should take it, with the same meaning. It doesn't matter whether a node was restarted or another one does the work by then: the key ends when it should, for everybody. The clocks of my computers are never exactly the same, and still the nodes must never tell me different things. And `swap` goes along with it: a key that has ended is not there any more. For example, after `put lock anna ttl 30`, `swap lock anna bert` gives `ok` within the 30 seconds and `no` afterwards, whichever node I ask.

# Questions and answers before the code

1. **A computer whose clock is completely wrong,** by an hour, say. The node that puts all writes in order goes by its own clock, so while a computer with a wrong clock does that work, keys can end an hour too early or too late. All nodes still say the same, a key that has ended stays gone, and keys without a time are never touched. I would do nothing more about it, as in an ordinary store. The other choice: the nodes compare their clocks and write a message to stderr when they differ by more than some seconds, but go on all the same.
2. **`get` and `scan` on the folder of a stopped node.** They would go by the clock of that computer, as in an ordinary store: a key whose time is over isn't shown, also if the node was stopped before that. So for a few seconds they can say something else than the nodes that run. The other choice: they show what the node knew when it was stopped, with keys that have ended long ago.

The answers (an AI plays the user and wrote them):

1. Leave it like that, a clock that is wrong by an hour is my problem. But the nodes must still agree about what is stored, and what was gone stays gone.
2. By the computer's own clock is fine.

# What was chosen later

* **How a key ends.** The node that puts all writes in order gives the key its end, by its own clock, at the moment when it puts the line into the list. All nodes store that same end, but none of them goes by its clock when it answers. Only the one that puts the writes in order looks at its clock, and when a key has ended by that, it puts a `del` into the list. It does so before it answers `none` or `no`. So a key ends at one place in the one list of writes, for everybody and for ever, whoever does the work later and whatever the clocks say.
* **Keys that nobody asks for** are taken away too: that node goes through all keys, a few at a time, once in about 10 seconds. So logins that are over don't fill the memory. In the files they stay, like everything that a node has written.
* **N** counts these `del`s, so it can skip a number for each key that has ended.
* **A line that waits.** The seconds start when the line comes into the list, not when it was sent, so waiting for a new leader or a slow disk takes nothing away from them.
* **Clocks that differ.** If another node does the work before the key ends, it ends by the clock of that one. So it is too early or too late by as much as the clocks of these two differ.
* **A `get` or `swap` that was asked in time** can be answered a moment after the end, still with the old value. That is right as long as nobody was told before it was asked that the key has ended, and nobody was.
* **Files.** The file of a node is like before, only a `put` in it can have an end. Files from before are read as they are; `tests/stores/before-ends.node` is one. The other way round, the program from before says that a file with such a `put` is damaged, and changes nothing. All nodes have to get the new program at the same time, as you said: the nodes talk a bit differently now.
* **The tests.** In the simulated groups, each node has a clock of its own that is up to 3 seconds wrong and is set while the group works. At the end, every answer has to fit the list, and no key may have ended earlier or later than the clocks allow.
