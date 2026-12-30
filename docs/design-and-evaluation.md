# What counts as a completed request?

A gateway can accept a request even when the destination is unreachable. To count a completion during an outage, Nearnet tracks who can answer locally and whether they have permission to do so.

See the [architecture](architecture.md) for the network layout, the [specification](spec.md) for message formats and the [vault policy](authority.md) for rules on serving copies.

## Who can answer during an outage?

Suppose Earth accepts an order just before the link drops. The buyer can still see a cached copy of the cart. Only the service that recorded the order can confirm it went through. Until the buyer receives that confirmation, the order stays uncertain.

| Component | What it can do | What limits it |
|---|---|---|
| Earth origin | Confirm a write or return a newly generated value. | The reply has to reach the reader before the deadline. |
| Gateway and peer | The gateway tunnels encrypted traffic. A peer can queue an approved export for the next contact. | A delivery receipt alone cannot confirm an application write. |
| Browser | Reuse a fresh page in its own cache or prefetch an eligible link. | A prediction that goes unused still costs bandwidth. |
| Authorized replica | Serve a signed copy to an allowed audience and search an indexed copy. | The grant and the copy must both be valid. During an outage the replica may still be waiting for a withdrawal. |
| Local service | Answer from regional state or commit a write it controls. | It needs working local dependencies, including any credentials required for the operation. |

## What the experiments measure

The regional study counts each scheduled task once. At each deadline (one second, one minute, one hour and one day), the completion rate is the number of successful tasks divided by **all starts**. A timeout, a dropped request or an expired response stays in the denominator. For example, if 80 of 100 requests finish by one minute and the rest never finish, the one-minute rate is 80% and the overall 95th percentile is infinite. The [analysis tables](analysis.md) also give latency among completed requests.

The simulator models access rules through task classes. The browser and vault tests separately check signatures, permissions, private data and recovery after a lost reply. Deliberately denied requests in those tests do not enter the simulated workload.

### Comparing policies

For each of ten seeds (101 through 110), the study gives each policy the same requests and resource limits. It averages Mars and Station for each policy and compares the two averages within each seed. The 95% intervals describe variation across those ten differences. They do not measure variation among human readers. Some regression tests use the same seeds.

Ten scenarios keep the demand sequence and change the operating conditions. Three change which objects people request. The [study configuration](../scenarios/study.json) lists the scenarios and policies. The fully local reference assumes the region can answer every task. The hindsight benchmark uses future requests to find the best fixed placement under a storage limit.

### Checking the models

- **Browser timing.** The [pilot](../lab/pilot.py) checks a cold request against three round trips plus serialization. It allows 5 ms below that estimate and the larger of 250 ms or 25% above it. During an outage the warm read must send zero bytes through the proxy and a fresh nonce request must fail.
- **Routing.** The [orbital checks](orbit.md) compare simple cases to within one microsecond and test route choices against exhaustive search on small graphs. The separate [JPL Horizons comparison](https://ssd-api.jpl.nasa.gov/doc/horizons.html) flags position errors above 5%.
- **Scale.** Weighting independent regions leaves their completion rates unchanged. The analysis flags differences above five percentage points between the two-seed and ten-seed estimates. The [shared-link study](trunk.md) tests what happens when regions compete for the same capacity.

## Related work

[HTTP caching](https://www.rfc-editor.org/rfc/rfc9111) governs reuse in the browser. [Predictive prefetching](https://www.microsoft.com/en-us/research/publication/using-predictive-prefetching-to-improve-world-wide-web-latency/) spends bandwidth ahead of a possible request. [Coda](https://www.cs.cmu.edu/~dga/15-849/papers/kistler-coda1992.pdf) describes working offline and resolving conflicts after reconnection.

[Ten Blue Links on Mars](https://cs.uwaterloo.ca/~jimmylin/publications/Clarke_etal_WWW2017.pdf) studies search across long delays. Nearnet also asks whether a reader can open the result before a deadline and whether a writer can confirm a change. The [technical report](../output/pdf/nearnet.pdf) explains how these questions relate to [BPv7](https://www.rfc-editor.org/rfc/rfc9171), [BPSec](https://www.rfc-editor.org/rfc/rfc9172) and scheduled routing. Nearnet has not been tested for interoperability with ION or BPv7.
