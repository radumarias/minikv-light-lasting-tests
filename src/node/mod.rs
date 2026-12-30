//! The same store on several computers.
//!
//! The nodes of a group agree on one list of writes. One of them, the leader, puts every write at the
//! end of its list and sends it to the others. When more than half of the nodes have it on their disks,
//! it is settled: it counts, and it never goes away again. This is the method that is known as Raft.
//!
//! * [`journal`]: what a node keeps on its disk
//! * [`message`]: what the nodes say to each other
//! * [`member`]: what a node does with it. It has no threads, no clock and no network of its own, so the
//!   tests can run a whole group in memory, with every kind of trouble.
//! * [`client`]: the lines of the user's scripts
//! * [`run`]: the real network, clock and threads

pub mod client;
pub mod journal;
pub mod member;
pub mod message;
pub mod run;
