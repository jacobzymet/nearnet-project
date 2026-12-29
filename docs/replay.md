# Comparing simulated and live peers

`lab/replay.py` runs the same sequence twice, once with `VirtualFed` in memory and once with two local `peer` processes connected over TLS 1.3. It pauses at six points to compare what each peer has stored and what it can still read.

Both implementations use the validators and storage code in `src/fed`. The comparison can catch differences in how the peers handle these events. A bug in shared code could affect both runs equally.

## Running and Verifying

Run `cargo build --locked --bins` followed by `.venv/bin/python lab/replay.py`. The Python driver compares the sender queue depth, both peers' item states, readable payloads, and rejection codes across six deterministic barriers:

| Barrier | Required observation |
| --- | --- |
| Partition | Four publications wait at the sender |
| Expiration | A three-second lease lapses without contact |
| Heal | Only the two authorized, live records arrive |
| Withdrawal | The retired item becomes unavailable |
| Receiver restart | Old, duplicate and expired frames are rejected |
| New restricted publication | Current import rules still deny it |

`results/replay.json` retains the virtual microsecond timestamps and elapsed live seconds separately. The test compares state transitions at barriers. Socket handshakes, scheduling and disk flush times can vary. The virtual packet trace checks conservation, serialization and drops independently of the mTLS session. Packet boundaries need not coincide with TLS records. This experiment uses public synthetic peer records. Signed publisher policy is tested separately by `lab/carriage.py`.
