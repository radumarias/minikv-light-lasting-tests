window.MINIKV = {
 "repo": "https://github.com/radumarias/minikv-light-lasting-tests",
 "setup": {
  "rows": [
   [
    "Coding agent",
    "asked the questions, built and tested",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "Reviewer",
    "reviewed each change",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "The person, played by an AI",
    "wrote the answers and approvals, for all four ways",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "Leading session",
    "ran the final checks, repeated and sorted the mistakes, gave the points, wrote this page",
    "1",
    "the same in all sessions",
    "high"
   ],
   [
    "Its helpers",
    "wrote the final checks, attacked the programs, judged the code (two judges), read the records",
    "started inside the leading session",
    "not recorded",
    "not recorded"
   ]
  ],
  "line": "coding agent, reviewer and played person: the same model, high effort",
  "same": "the same, high"
 },
 "i": 2,
 "open": 6,
 "roles": false,
 "own_commits": 55,
 "requests": [
  {
   "n": 1,
   "step": 1,
   "title": "The store",
   "what": "Keep keys and values on the disk: put, get, delete, list and load, with `ok` only when the data is safe.",
   "issue": "0001-store.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F1",
     "title": "A write that was already visible could vanish",
     "text": "A random test ran on a simulated disk. After a failed write to the disk, a change that `get` had shown was gone at the next power cut.",
     "by": "the lasting random tests",
     "where": "code",
     "commit": "d50c867"
    },
    {
     "id": "F2",
     "title": "A waiting `load` could miss a write",
     "text": "A killed `put` had left its data whole. A `load` that was waiting didn't see it.",
     "by": "the review",
     "where": "code",
     "commit": "692ed0d"
    },
    {
     "id": "F3",
     "title": "Reading the output could block the program",
     "text": "It printed while it held the lock. So whoever read the output couldn't use the same store meanwhile.",
     "by": "the review",
     "where": "code",
     "commit": "692ed0d"
    }
   ],
   "missed": [
    {
     "id": "W1",
     "title": "\"Not made\", though it was",
     "text": "After two failed calls to the disk in a row, the program says that a change was not made. It was made.",
     "points": 3,
     "step": 1
    },
    {
     "id": "W2",
     "title": "A restored folder isn't made safe",
     "text": "If somebody has just put the folder back from a copy, the program says `ok` without making the folder itself safe. A power cut at that moment can take confirmed data away. Seen in the calls to the system, not in a real power cut.",
     "points": 2.5,
     "step": 1
    },
    {
     "id": "W3",
     "title": "A write waits behind many readers",
     "text": "With four or more programs that read without a pause, a `put` waits very long.",
     "points": 1.5,
     "step": 1
    }
   ],
   "before": "ef959a4",
   "commits": [
    {
     "hash": "e05b869",
     "at": "29 23:06",
     "subject": "The store and its commands",
     "role": "coder"
    },
    {
     "hash": "2585118",
     "at": "29 23:06",
     "subject": "Tests: the real program, and a simulated disk that stops and fails",
     "role": "coder"
    },
    {
     "hash": "ee451a5",
     "at": "29 23:06",
     "subject": "Fuzz targets for the input of load and for the data file",
     "role": "coder"
    },
    {
     "hash": "d50c867",
     "at": "29 23:12",
     "subject": "Keep a whole group also if the next one was cut off behind it",
     "role": "coder"
    },
    {
     "hash": "442929f",
     "at": "29 23:12",
     "subject": "The issue: questions, answers and later choices",
     "role": "coder"
    },
    {
     "hash": "fa900b2",
     "at": "29 23:14",
     "subject": "How long the checks took",
     "role": "coder"
    },
    {
     "hash": "692ed0d",
     "at": "29 23:26",
     "subject": "After the review: print without the lock, keep what a stopped writer left",
     "role": "coder"
    },
    {
     "hash": "e72702a",
     "at": "29 23:29",
     "subject": "Ask strace whether it works before the sync test relies on it; check times",
     "role": "coder"
    },
    {
     "hash": "b43d59e",
     "at": "29 23:37",
     "subject": "compact by a second user leaves the file to the shared group; a test for compact in a waiting load",
     "role": "coder"
    }
   ]
  },
  {
   "n": 2,
   "step": 2,
   "title": "Keys that end",
   "what": "A key can get a time in seconds. After that it is gone by itself.",
   "issue": "0002-ends.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F4",
     "title": "A wrong answer was built in",
     "text": "The user had given a wrong answer. The agent and the reviewer both took it for right. The user noticed it and corrected it.",
     "by": "the user, who corrected an answer",
     "where": "plan",
     "commit": "789dfc3"
    }
   ],
   "missed": [],
   "before": "b43d59e",
   "commits": [
    {
     "hash": "ccbe0cd",
     "at": "30 00:30",
     "subject": "Request 2 as the user wrote it: keys that end by themselves",
     "role": "coder"
    },
    {
     "hash": "d9e0a63",
     "at": "30 00:38",
     "subject": "Keys that end by themselves, with tests on a clock that can be set",
     "role": "coder"
    },
    {
     "hash": "d4ee21f",
     "at": "30 00:38",
     "subject": "check.sh: run the fuzz targets side by side",
     "role": "coder"
    },
    {
     "hash": "a1532db",
     "at": "30 00:38",
     "subject": "Issue 2: questions, answers and later choices; check times",
     "role": "coder"
    },
    {
     "hash": "34a2e34",
     "at": "30 00:46",
     "subject": "From the review: a limit for waiting in a test, and a key with a time at every moment to stop",
     "role": "coder"
    }
   ]
  },
  {
   "n": 3,
   "step": 2,
   "title": "All or nothing",
   "what": "`batch` makes many changes at once, all of them or none.",
   "issue": "0003-batch.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F5",
     "title": "A test that failed by chance",
     "text": "A list without changes left the test in a state that it didn't expect.",
     "by": "the review",
     "where": "test",
     "commit": "d3be734"
    }
   ],
   "missed": [],
   "before": "34a2e34",
   "commits": [
    {
     "hash": "012668e",
     "at": "30 00:47",
     "subject": "Request 3 as the user wrote it: batch",
     "role": "coder"
    },
    {
     "hash": "789dfc3",
     "at": "30 00:48",
     "subject": "In load, only digits behind ttl are a time: the user corrected answer 3 of request 2",
     "role": "coder"
    },
    {
     "hash": "847c5ad",
     "at": "30 00:55",
     "subject": "batch: all lines at once, or none of them",
     "role": "coder"
    },
    {
     "hash": "f56a3f7",
     "at": "30 00:55",
     "subject": "Issue 3: questions, answers and later choices; check times",
     "role": "coder"
    },
    {
     "hash": "d3be734",
     "at": "30 01:02",
     "subject": "From the review: a store for the damage tests always ends with a change; a big batch is one group",
     "role": "coder"
    }
   ]
  },
  {
   "n": 4,
   "step": 2,
   "title": "Files that stay small",
   "what": "The program makes its files small by itself.",
   "issue": "0004-tidy.md",
   "links": [],
   "note": "The review found nothing that had to change. Making a big store small took longer than the user had been told.",
   "found": [],
   "missed": [
    {
     "id": "W4",
     "title": "Not enough room for a big write",
     "text": "When the store's own data takes a good part of the disk, about a quarter to a half, old data fills the rest. Then no big write and no `compact` works. Small writes still do.",
     "points": 1.5,
     "step": 2
    },
    {
     "id": "W5",
     "title": "The owner is locked out",
     "text": "When a write of somebody else makes the file small, the owner or a person with special rights can't use the store any more.",
     "points": 1.5,
     "step": 2
    },
    {
     "id": "W6",
     "title": "A small write fills the disk for a moment",
     "text": "On a rather full disk, each small `put` can take all the room for a moment, and writes of other programs fail.",
     "points": 0.5,
     "step": 2
    },
    {
     "id": "W7",
     "title": "A link is replaced by a file",
     "text": "If the data file is a link to another place, the program puts an ordinary file there without asking.",
     "points": 0.5,
     "step": 2
    },
    {
     "id": "W8",
     "title": "Keys made on purpose slow it down",
     "text": "Somebody can make keys that share one checksum. Then every write rewrites the whole store.",
     "points": 0.5,
     "step": 2
    }
   ],
   "before": "d3be734",
   "commits": [
    {
     "hash": "f01ddf2",
     "at": "30 01:06",
     "subject": "Request 4 as the user wrote it: the files stay small by themselves",
     "role": "coder"
    },
    {
     "hash": "4f38575",
     "at": "30 01:21",
     "subject": "The store makes its file small by itself after a change",
     "role": "coder"
    },
    {
     "hash": "eb5f13d",
     "at": "30 01:21",
     "subject": "Issue 4: questions, answers and later choices; check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 5,
   "step": 3,
   "title": "Several computers",
   "what": "Three or more computers, called nodes, hold the same data and go on when one of them breaks.",
   "issue": "0005-nodes.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F6",
     "title": "What a killed node left wasn't safe",
     "text": "It told the others about writes that its own disk could still lose. After a kill and then a power cut, confirmed data was gone.",
     "by": "the lasting random tests",
     "where": "code",
     "commit": "98f23c0"
    },
    {
     "id": "F7",
     "title": "A list of nodes that was changed",
     "text": "The agent asked what a different list means. The answer was that it is an error.",
     "by": "the questions before the code",
     "where": "plan",
     "commit": "f595f84"
    },
    {
     "id": "F8",
     "title": "Slow disks stopped the group",
     "text": "When each write to the disk took 0.7 seconds, clients got little more than `retry` for up to 30 seconds.",
     "by": "the review",
     "where": "code",
     "commit": "ec374f7"
    },
    {
     "id": "F9",
     "title": "Big values filled the network",
     "text": "50 clients with values of 1 MB, and nothing got done.",
     "by": "the review",
     "where": "code",
     "commit": "ec374f7"
    },
    {
     "id": "F10",
     "title": "A leader kept its job and did nothing",
     "text": "Between 1.8 and 2.2 seconds for each write to the disk, the leading node refused what others passed on.",
     "by": "the review",
     "where": "code",
     "commit": "3323b4e"
    },
    {
     "id": "F11",
     "title": "The fix made a new mistake",
     "text": "With one node off and a slow disk at another, nobody was chosen to lead. Half of this came from the fix before it.",
     "by": "the review",
     "where": "code",
     "commit": "bffc5bf"
    }
   ],
   "missed": [
    {
     "id": "W9",
     "title": "260 clients that never read",
     "text": "About 260 connections that ask and don't read the answers stop all three nodes.",
     "points": 1.5,
     "step": 3
    },
    {
     "id": "W10",
     "title": "A long pause when a node comes back",
     "text": "A node missed 300 MB and comes back. If the leading node dies right then, the group gives no answer for 34 seconds. 10 are allowed.",
     "points": 1.5,
     "step": 3
    },
    {
     "id": "W11",
     "title": "Slow disks stop the group",
     "text": "When every disk is slow, the group stops. Here that begins at about 1.5 to 2.5 seconds for each write to the disk. It holds out longer than the other ways.",
     "points": 1.5,
     "step": 3
    }
   ],
   "before": "eb5f13d",
   "commits": [
    {
     "hash": "e7dff49",
     "at": "30 04:17",
     "subject": "Request 5 as the user wrote it: the store on several computers",
     "role": "coder"
    },
    {
     "hash": "717999f",
     "at": "30 04:35",
     "subject": "Nodes: a group of computers that agree on one list of writes, with a simulated group for the tests",
     "role": "coder"
    },
    {
     "hash": "98f23c0",
     "at": "30 04:45",
     "subject": "Nodes: tests with real programs, with the node's file on a failing disk, and four fuzz targets; what a stopped node left is safe before others hear of it",
     "role": "coder"
    },
    {
     "hash": "f595f84",
     "at": "30 04:59",
     "subject": "Nodes: tests for what may never be settled or come late, two lost folders; the issue with answers and later choices",
     "role": "coder"
    },
    {
     "hash": "95215db",
     "at": "30 05:05",
     "subject": "A leader that waits for its disk stays the leader for a while; check.sh runs the tests with nodes beside others; check times",
     "role": "coder"
    },
    {
     "hash": "ec374f7",
     "at": "30 06:33",
     "subject": "Nodes: slow disks and much work make no retry",
     "role": "coder"
    },
    {
     "hash": "5794db5",
     "at": "30 06:33",
     "subject": "Tests: a checksum that happens to look like the key is no mistake",
     "role": "coder"
    },
    {
     "hash": "34b5c9d",
     "at": "30 06:33",
     "subject": "Nodes: what was chosen after the first review; check times",
     "role": "coder"
    },
    {
     "hash": "cd3e493",
     "at": "30 06:41",
     "subject": "Nodes: nothing is passed on to a leader that has been silent for a while",
     "role": "coder"
    },
    {
     "hash": "3323b4e",
     "at": "30 07:22",
     "subject": "Nodes: a leader with a very slow disk gives its place to a quicker node",
     "role": "coder"
    },
    {
     "hash": "3b4ca69",
     "at": "30 07:22",
     "subject": "Nodes: what was chosen after the second review; check times",
     "role": "coder"
    },
    {
     "hash": "bffc5bf",
     "at": "30 08:09",
     "subject": "Nodes: a slow node that is needed is waited for",
     "role": "coder"
    },
    {
     "hash": "24aa757",
     "at": "30 08:09",
     "subject": "Nodes: what was chosen after the third review; check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 6,
   "step": 4,
   "title": "Swap",
   "what": "Change a value only if nobody was faster. Among many who try, one wins.",
   "issue": "0006-swap.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F12",
     "title": "Memory grew with every new key",
     "text": "After one single `swap`, the leading node needed more and more memory, 197 MB instead of 4 MB after two million keys. After days it would have been stopped.",
     "by": "the review",
     "where": "code",
     "commit": "eaa5046"
    },
    {
     "id": "F13",
     "title": "`retry`, then an old value, then done after all",
     "text": "A `get` right after a `retry` could show the old value, and then the `swap` was carried out. Somebody could take a wrong decision.",
     "by": "the review",
     "where": "code",
     "commit": "eaa5046"
    }
   ],
   "missed": [
    {
     "id": "W12",
     "title": "Many swaps on a slow disk stop the group",
     "text": "50 clients send 1,000 `swap` lines each on a very slow disk. Everybody gets nothing but `retry` for 13 seconds. (Simulated disk.)",
     "points": 1.5,
     "step": 4
    }
   ],
   "before": "24aa757",
   "commits": [
    {
     "hash": "c702903",
     "at": "30 09:10",
     "subject": "Request 6 as the user wrote it: swap",
     "role": "coder"
    },
    {
     "hash": "6113096",
     "at": "30 09:17",
     "subject": "swap: puts a new value in place of the old one, in a store and on nodes",
     "role": "coder"
    },
    {
     "hash": "9e7d1a4",
     "at": "30 09:19",
     "subject": "Check times",
     "role": "coder"
    },
    {
     "hash": "eaa5046",
     "at": "30 09:46",
     "subject": "swap, from the review: forget settled keys at once; a get shows whether a write with retry was done; tests for both",
     "role": "coder"
    }
   ]
  },
  {
   "n": 7,
   "step": 4,
   "title": "Keys that end, on nodes too",
   "what": "All nodes agree on when a key has ended, also when their clocks don't.",
   "issue": "0007-ends-on-nodes.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F14",
     "title": "A case that random tests rarely meet",
     "text": "A key ends before its own `put` is settled. The program was right. Now a test of its own looks at it.",
     "by": "the review",
     "where": "test",
     "commit": "a8cbe99"
    }
   ],
   "missed": [],
   "before": "eaa5046",
   "commits": [
    {
     "hash": "891d659",
     "at": "30 10:03",
     "subject": "Request 7 as the user wrote it: keys that end, on nodes too",
     "role": "coder"
    },
    {
     "hash": "594cd8a",
     "at": "30 10:14",
     "subject": "Keys that end, on nodes too: the leader gives them their end and takes them away in the list",
     "role": "coder"
    },
    {
     "hash": "245005b",
     "at": "30 10:18",
     "subject": "Check times",
     "role": "coder"
    },
    {
     "hash": "a8cbe99",
     "at": "30 10:37",
     "subject": "From the review: a test for a key that ends before its put is settled; check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 8,
   "step": 5,
   "title": "Repair",
   "what": "Bring back a damaged store up to the first damage, and say what is lost.",
   "issue": "0008-repair.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F15",
     "title": "A mistyped folder, and a disk that fails",
     "text": "Two answers changed the plan. `repair` without a store there is an error, and a disk that can't be read isn't taken for a damaged file.",
     "by": "the questions before the code",
     "where": "plan",
     "commit": "9e91f8c"
    },
    {
     "id": "F16",
     "title": "A small store stayed unusable",
     "text": "If the first part of the file of a small store was damaged, `repair` refused for ever.",
     "by": "the review",
     "where": "code",
     "commit": "de8eaeb"
    }
   ],
   "missed": [
    {
     "id": "W13",
     "title": "Old stores get less back",
     "text": "One damaged byte among 1,000 loaded lines, in a store that the version before had written: `repair` goes back to before the whole `load`. The way without a method keeps all 778 writes before the damage.",
     "points": 1.5,
     "step": 5
    },
    {
     "id": "W14",
     "title": "The damaged note isn't kept",
     "text": "When the data and the small note beside it are both damaged, `repair` doesn't keep the damaged note.",
     "points": 0.5,
     "step": 5
    }
   ],
   "before": "a8cbe99",
   "commits": [
    {
     "hash": "c694562",
     "at": "30 14:04",
     "subject": "Request 8 as the user wrote it: repair",
     "role": "coder"
    },
    {
     "hash": "9e91f8c",
     "at": "30 14:15",
     "subject": "repair: keeps every write before the damage and puts the damaged file aside; load marks its lines as writes of their own",
     "role": "coder"
    },
    {
     "hash": "de8eaeb",
     "at": "30 14:27",
     "subject": "From the review: a store of single writes needs no first sector; a lost file sends nobody to repair; tests that notice lost marks and names that aren't safe",
     "role": "coder"
    },
    {
     "hash": "45ae49b",
     "at": "30 14:30",
     "subject": "Check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 9,
   "step": 5,
   "title": "Backup",
   "what": "Make a whole copy of a store in a new folder, or none.",
   "issue": "0009-backup.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F17",
     "title": "The new random test was wrong",
     "text": "It failed in 5 of 6 runs, and the agent had been lucky once. The program was right.",
     "by": "the review",
     "where": "test",
     "commit": "022142b"
    }
   ],
   "missed": [],
   "before": "45ae49b",
   "commits": [
    {
     "hash": "8e10eed",
     "at": "30 14:34",
     "subject": "Request 9 as the user wrote it: backup",
     "role": "coder"
    },
    {
     "hash": "dbd7587",
     "at": "30 14:40",
     "subject": "backup: a whole copy in a new folder, or none",
     "role": "coder"
    },
    {
     "hash": "022142b",
     "at": "30 14:52",
     "subject": "From the review: ends in the tests of a node's file begin at 1; tests for the last moment and the rights of a backup; check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 10,
   "step": 5,
   "title": "Count",
   "what": "Say how many keys there are, all of them or those that start alike.",
   "issue": "0010-count.md",
   "links": [],
   "note": "The review found nothing.",
   "found": [],
   "missed": [],
   "before": "022142b",
   "commits": [
    {
     "hash": "4d92bdf",
     "at": "30 14:55",
     "subject": "Request 10 as the user wrote it: count",
     "role": "coder"
    },
    {
     "hash": "6c5898b",
     "at": "30 14:58",
     "subject": "count: how many keys there are, or start with some bytes",
     "role": "coder"
    }
   ]
  },
  {
   "n": 11,
   "step": 5,
   "title": "A long list in parts",
   "what": "Read a long list piece by piece.",
   "issue": "0011-page.md",
   "links": [],
   "note": "The review found nothing.",
   "found": [],
   "missed": [],
   "before": "6c5898b",
   "commits": [
    {
     "hash": "a9c7429",
     "at": "30 15:02",
     "subject": "Request 11 as the user wrote it: a long list in parts",
     "role": "coder"
    },
    {
     "hash": "dc58dd0",
     "at": "30 15:05",
     "subject": "scan in parts: after a key, and at most so many",
     "role": "coder"
    }
   ]
  }
 ],
 "four": {
  "ways": [
   "Plain",
   "Light",
   "Light with lasting tests",
   "Full method"
  ],
  "steps": [
   {
    "title": "The store",
    "what": "put, get, delete, scan, load and compact on one computer",
    "dollars": [
     3.34,
     7.1,
     11.3,
     17.25
    ],
    "ai_minutes": [
     6.5,
     12.9,
     20.0,
     37.8
    ],
    "check_minutes": [
     0.9,
     4.6,
     24.0,
     52.7
    ],
    "whole_minutes": [
     7.4,
     16.8,
     43.5,
     58.3
    ],
    "causes": [
     5,
     6,
     3,
     6
    ],
    "weighted": [
     10,
     10.5,
     7,
     11
    ],
    "clean": [
     3.88,
     3.83,
     4.12,
     3.38
    ],
    "product": [
     719,
     1034,
     1165,
     931
    ],
    "tests": [
     625,
     386,
     1771,
     1603
    ],
    "complexity": [
     24,
     28,
     25,
     10
    ]
   },
   {
    "title": "Three changes",
    "what": "keys that end by themselves, many writes at once or none, and files that stay small",
    "dollars": [
     5.55,
     11.83,
     14.05,
     31.41
    ],
    "ai_minutes": [
     9.8,
     20.4,
     22.5,
     52.5
    ],
    "check_minutes": [
     5.7,
     19.7,
     45.6,
     85.0
    ],
    "whole_minutes": [
     14.9,
     40.2,
     67.7,
     110.0
    ],
    "causes": [
     6,
     3,
     5,
     5
    ],
    "weighted": [
     5,
     5,
     4.5,
     5
    ],
    "clean": [
     3.96,
     3.33,
     4.0,
     3.38
    ],
    "product": [
     974,
     1542,
     1441,
     1172
    ],
    "tests": [
     1121,
     699,
     2625,
     4693
    ],
    "complexity": [
     30,
     29,
     28,
     10
    ]
   },
   {
    "title": "Several computers",
    "what": "three or more nodes with the same data, which go on when one breaks",
    "dollars": [
     8.53,
     14.48,
     43.68,
     47.0
    ],
    "ai_minutes": [
     20.3,
     31.0,
     73.8,
     87.3
    ],
    "check_minutes": [
     14.8,
     28.5,
     194.5,
     198.2
    ],
    "whole_minutes": [
     35,
     58,
     258,
     233
    ],
    "causes": [
     6,
     5,
     3,
     7
    ],
    "weighted": [
     8.5,
     5.5,
     4.5,
     10
    ],
    "clean": [
     4.08,
     3.88,
     3.54,
     3.71
    ],
    "product": [
     3013,
     4568,
     4842,
     2999
    ],
    "tests": [
     2588,
     1250,
     5765,
     11060
    ],
    "complexity": [
     41,
     56,
     73,
     10
    ]
   },
   {
    "title": "Two changes",
    "what": "change a value only if nobody was faster, and keys that end on all nodes",
    "dollars": [
     7.96,
     13.99,
     17.81,
     41.18
    ],
    "ai_minutes": [
     14.4,
     21.3,
     25.5,
     58.2
    ],
    "check_minutes": [
     17.0,
     23.5,
     63.9,
     267
    ],
    "whole_minutes": [
     31,
     44,
     91,
     268
    ],
    "causes": [
     3,
     1,
     1,
     2
    ],
    "weighted": [
     5,
     3,
     1.5,
     2
    ],
    "clean": [
     4.21,
     3.42,
     3.46,
     3.75
    ],
    "product": [
     3463,
     5180,
     5218,
     3222
    ],
    "tests": [
     3267,
     1554,
     6785,
     14467
    ],
    "complexity": [
     47,
     65,
     73,
     10
    ]
   },
   {
    "title": "Four changes",
    "what": "repair a damaged store, make a copy, count, and read a long list in parts",
    "dollars": [
     6.07,
     15.45,
     16.47,
     46.54
    ],
    "ai_minutes": [
     10.6,
     25.8,
     24.3,
     74.5
    ],
    "check_minutes": [
     7.0,
     20.9,
     47.7,
     333.7
    ],
    "whole_minutes": [
     17.8,
     46.6,
     72.6,
     363.4
    ],
    "causes": [
     8,
     5,
     2,
     5
    ],
    "weighted": [
     15.5,
     7.5,
     2,
     7.5
    ],
    "clean": [
     4.125,
     3.625,
     3.625,
     3.417
    ],
    "product": [
     3875,
     6207,
     5861,
     3849
    ],
    "tests": [
     4049,
     1925,
     8310,
     20698
    ],
    "complexity": [
     59,
     65,
     73,
     10
    ]
   }
  ]
 },
 "others": [
  {
   "repo": "https://github.com/radumarias/minikv-plain",
   "page": "https://claude.ai/artifact/Hb2oZk1xbA2sgMMWGqRCwu"
  },
  {
   "repo": "https://github.com/radumarias/minikv-light",
   "page": "https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC"
  },
  {
   "repo": "https://github.com/radumarias/minikv-light-lasting-tests",
   "page": "https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q"
  },
  {
   "repo": "https://github.com/radumarias/minikv-full",
   "page": "https://claude.ai/artifact/9bV9phY1TaCnZrGiyK7ts3"
  }
 ],
 "diagram": {
  "nodes": {
   "ask": [
    "person",
    "The user",
    "writes a request"
   ],
   "questions": [
    "coder",
    "Coding agent",
    "asks what is open"
   ],
   "answers": [
    "person",
    "The user",
    "answers"
   ],
   "build": [
    "coder",
    "Coding agent",
    "builds and tests it"
   ],
   "lasting": [
    "auto",
    "Lasting tests",
    "random, fuzzing, power cuts"
   ],
   "review": [
    "other",
    "Reviewing agent",
    "reads and tries it"
   ],
   "done": [
    "auto",
    "Finished",
    "the tests stay"
   ]
  },
  "edges": "ask --> questions\nquestions --> answers\nanswers --> build\nbuild --> lasting\nlasting -.->|red| build\nlasting -->|green| review\nreview -.->|a mistake| build\nreview -->|nothing left| done",
  "steps": [
   {
    "at": "ask",
    "text": "The user wants `swap`: change a value only if nobody was faster. An AI played the user."
   },
   {
    "at": "questions",
    "via": [
     "ask>questions"
    ],
    "text": "The agent asks three questions before it writes code."
   },
   {
    "at": "answers",
    "via": [
     "questions>answers"
    ],
    "text": "The user answers. This time no answer changes the plan."
   },
   {
    "at": "build",
    "via": [
     "answers>build"
    ],
    "text": "The agent builds `swap`, and it adds `swap` to the random tests that the project already has."
   },
   {
    "at": "lasting",
    "via": [
     "build>lasting"
    ],
    "green": [
     "lasting"
    ],
    "text": "Random clients, fuzzing, and simulated power cuts and broken networks run on the new program. The agent also plants eight mistakes on purpose, to see whether the tests notice them. Everything is green in the end."
   },
   {
    "at": "review",
    "via": [
     "lasting>review"
    ],
    "red": [
     "review"
    ],
    "text": "A second agent reads the code. After one `swap`, the memory of the leading node grows with every new key. It measures it: 197 MB instead of 4 MB."
   },
   {
    "at": "build",
    "via": [
     "review>build"
    ],
    "text": "The first agent fixes that and a second mistake, and adds tests for both."
   },
   {
    "at": "review",
    "via": [
     "lasting>review"
    ],
    "green": [
     "review"
    ],
    "text": "The second look finds nothing."
   },
   {
    "at": "done",
    "via": [
     "review>done"
    ],
    "text": "The new tests stay in the project and guard every later change."
   }
  ]
 }
};
