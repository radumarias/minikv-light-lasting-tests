# 10. Count

What the user wrote:

> I want to know how many things are in a store without printing them all. `minikv <dir> count` prints the number. `minikv <dir> count PREFIX` counts only the keys that start with PREFIX. For example, with milk, milkshake and eggs in the store, `count` prints 3 and `count milk` prints 2.

# Questions and answers before the code

1. **`count` where there is no store** (the folder is missing or empty). I would print `0` with exit code 0 and make nothing, as `scan` prints an empty list there. The other choice: exit code 3, as for `repair` and `backup`, so that you notice a wrong folder name.
2. **An empty PREFIX, `count ""`,** for example because a variable in your script is empty. Every key starts with nothing, so I would count all of them. The other choice: exit code 2, as for an empty key in `get`.
3. **A PREFIX with more than 1024 bytes.** No key can be that long, so I would print `0`. The other choice: exit code 2, as `get` does for such a key.

The answers (an AI plays the user and wrote them):

1. As you say, `0` with exit code 0, also where there is no store, and make nothing.
2. As you say, all keys.
3. As you say, `0`: no key starts with it, so that is the true number.

# What was chosen later

* **What it counts** is what `scan` would show at that moment. A key that has ended isn't counted, and a damaged store gives no number but exit code 3.
* **How long it takes:** as long as any other command, because the whole store is checked first.
