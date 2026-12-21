# Reuse across World stages and compiler workers

These measurements cover the hosted notebook path through delivery to
the next model request. They exclude model inference. The [campaign
commands](usage.md#reproduce-the-measurements) exercise actual sessions.
The 50-turn and 80-turn campaigns use minimal tracing. The history and
placement probes use full tracing, one measured turn per condition.
Builds and campaigns overlapped on this host. Use single-turn probes to
identify work and compare allocations. Wall times are directional.

## What changed on a warm turn

The baseline (`b6e9c0e17d`) already selects canonical support. The
intermediate build (`92ea405886`) adds source qualification, package and
native component reuse, trims sibling offers and splits live dependency
transfer. The final build (`6577d96824`) also selects support for multiple
items sharing one executable stage. All three keep values and execution in Rust.

| 50 matched displays | Baseline | Intermediate | Final |
| --- | ---: | ---: | ---: |
| Delivery p50 / p95, ms | 1,415 / 2,414 | 1,287 / 2,250 | 1,244 / 2,201 |
| Compiler service p50, ms | 1,051 | 959 | 919 |
| Outside compiler service p50, ms | 370 | 326 | 320 |
| Preparation p50, MB allocated | 1,129 | 1,002 | 1,000 |
| Projection p50, MB allocated | 302 | 169 | 169 |
| Compile cycle p50, MB allocated | 497 | 502 | 501 |
| Turns with over 1 s of preparation GC | 4 | 3 | 3 |

Most of the allocation change appears in projection. A single-item warm
display already qualified for selection. Its small difference between the
last two columns does not isolate an effect of the stage change. Intervals
nest and medians are computed separately. MB is decimal. The 1,000 MB
is total allocation during a preparation, distinct from the amount kept
alive between turns.

## The unit of selection

A binding warmup generated two executable items in a single stage. The
old admission test counted items. With two it retained 16,765 support
groups from 32 owners. The next display needed 29. The change in module
products also meant that the runtime compiled all 29 groups again.

[The compiler worklist](../../bridge/haskell/src/Tidepool/CompilerProducts.hs)
now starts with every item root when a single executable stage covers the
whole submission. Rust checks that stage against the complete ordered item
list. Each item acquires only its own transitive closure. This leaves 29
support groups and the same 143 scaffold groups in the binding warmup.
The display reuses all 29 support groups and compiles one group for the
new code. Multi-stage submissions and prior-stage or exact-input
recovery still use whole products.

| Prior history | Delivery ms, baseline / intermediate / final | Group compilation ms, baseline / intermediate / final |
| --- | ---: | ---: |
| No added history | 2,391 / 2,969 / 1,728 | 21.6 / 16.3 / 31.7 |
| 128 messages | 1,515 / 1,393 / 1,476 | 22.6 / 19.2 / 16.1 |
| 128 bindings | 2,016 / 2,085 / 1,442 | 403.7 / 413.4 / 13.3 |
| Both | 3,884 / 2,068 / 1,514 | 684.8 / 413.3 / 13.2 |

Each time is a single observation. For example, the intermediate control
spent 1,538 ms in preparation GC. Both final binding histories reused 29
HOME and 659 package occurrences in the linker. The group timings count
absent group images compiled during the measured display. They exclude
whole-program images and the preceding warmup. We matched the accepted
output for every owner against the roster count. An interleaved raw
projection log line in the intermediate combined case was outside those
records.

The intermediate revision helps distinguish two optimizations. Matching
closed native components by their exact imports can avoid relinking.
It cannot guarantee reusable compiled code when a producer changes the
selection under the same source. Fixing the producer removes the mismatch
in this history. An end-to-end test exercises disjoint roots in one stage,
one with a package dependency, and checks a later use of the issued values.

## Transfer and repeated compiler work

For a captured ordinary display, the previous live dependency document
occupied 1,852,760 bytes per stage. The new compiler wrote a 216,706-byte
base once and a 3,788-byte descriptor each time. A warm hit eliminated
99.8% of the physical dependency bytes. This comparison covers the
dependency files alone. The receiving process still needs the logical
evidence. Both stages had 80 matching sources, 80 modules and 174
resolutions. Across runs we compared support and generated sources after
normalizing the workspace identity, scaffold name, model selection and
segment commitment.

The [live contract](../../docs/compiler-work-map.md) requires a matched
worker and host. An exact file offer allows omission of the base. The
current target, ordered slots and captured source domain still have to
match. Finite compilation and cold recovery retain self-contained evidence.
On the warm display the compiler also reused all 698 prepared package
groups (475,728 bytes of site-free encoding) and lowered zero. It reused
79 source products. That workload does not exercise the captured actor's
canonical header path.

## Worker placement

The placement probe seeds a sibling actor and a primary actor on separate
workers. It sends the primary actor's display to either worker. Each
cell below compares the same three builds as the warm campaign.

| Display | Original worker | Other worker |
| --- | ---: | ---: |
| Delivery, ms | 3,574 / 2,966 / 2,151 | 5,534 / 4,145 / 4,038 |
| Preparation, MB | 2,806 / 2,155 / 2,129 | 4,333 / 3,940 / 3,608 |
| Projection, MB | 281 / 143 / 133 | 1,466 / 1,331 / 1,015 |
| Host native phase, ms | 690 / 691 / 69 | 628 / 650 / 69 |

Both final displays accepted the same 29 support identities as the
intermediate build. The original worker reused all 29. The other worker
reused eight and projected 21 again. The intermediate build offered 9,319 groups
on the other worker. The final build offered eight. One of the four owners
with reusable groups emitted an empty output row. The compiler reused
everything in that owner and still issued a local index. Count projection
decisions separately from output rows.

Both final displays reused 79 source qualifications. The original worker
also recorded 74 physical header reuses. The dependency base hit only on
the other worker. Each display made 174 physical package reads for 449
root requests. Neither prepared a new package unit. The original worker
spent 20 ms in projection GC and the other spent 1,004 ms. The other
worker also allocated 882 MB more in projection. A shared cache for
prepared units alone would not remove that work.

Setup and display together prepared 1,854 units from 1,155 distinct
origins in each final placement run. Of those origins, 699 occurred on
both workers. Sharing preparation across workers could help startup.

## Eight actors on two workers

Each run delivered 80 distinct displays in ten waves. We matched the
workloads and joined all 160 measured admissions per run to worker
events. The runner's aggregate grant summary was incomplete in all three
runs. Individual grants, request completions and releases reconciled.
Every measured request had two foreground jobs and two capabilities.
Throughput divides 80 by summed wave duration, excluding setup and checks
between waves.

| Measure | Baseline | Intermediate | Final |
| --- | ---: | ---: | ---: |
| Delivery p50 / p95, ms | 7,050 / 12,091 | 6,127 / 13,229 | 6,286 / 12,412 |
| Compiler service p50, ms | 2,226 | 1,672 | 1,672 |
| Preparation p50, MB allocated | 2,679 | 2,041 | 2,028 |
| Turns per second | 0.6711 | 0.6591 | 0.6605 |
| Worker changes in 72 transitions | 11 | 23 | 22 |
| Rotations including setup and teardown | 1 | 2 | 2 |
| Peak observed worker RSS at request completion, MiB | 7,627 | 8,953 | 8,534 |

The lower median did not yield higher throughput. In the final run the
50 transitions that stayed on the same worker took a median 5,451 ms.
Eighteen switched while the previous worker was still serving, with a
median 7,004 ms. Four followed a rotation start. The slowest display was
the first preparation on a replacement worker. It spent 8,033 ms queued
and 8,709 ms in compiler service, including 3,214 ms of preparation GC.
Both rotations followed readings above the 7,168 MiB threshold. One run
per revision cannot establish why peak RSS or placements changed.

The next useful comparison would hold the starting worker and history
fixed, varying placement through planning and preparation together. Of
the final 72 transitions, 52 planned on the previous worker and five of
those moved before preparation. Measure time waiting for that worker as
well as preparation cost. The other open question is which retained
objects bring the compiler to rotation under several actor histories.

## Which retained products account for the heap?

An instrumented build removed whole encoded rows, HOME projections or
both immediately after source publication. All four runs used identical
compiler bytes and display source. The two displays each accepted the
same 29 support identities. After the second display the control retained
1,234.2 MB live and copied 1,075.9 MB at a forced collection.

| Removed | Live MB saved | Copied MB saved |
| --- | ---: | ---: |
| Encoded rows | 29.22 | 1.15 |
| HOME projections | −16.47 | −16.29 |
| Both | 12.95 | −14.91 |

The HOME cut removed 19,563 retained group references. Immediately after
publication, live memory changed by less than 0.01 MB. The cut lost the
original observation for all 29 groups later used. Removing those references
alone provides no basis for estimating the total memory in the objects they
point to. Other paths can keep the same objects live. The shipping worker
keeps both caches. It drops unused sibling offers when publishing a local
selection. The forced collections and heap samples are diagnostic only.
Two incomplete donor runs failed during source publication or transaction
close and were excluded. The successful donor rerun used a fresh directory.

## Reproduction and scope

Use the [hosted measurement commands](usage.md#reproduce-the-measurements)
at each revision above with a fresh output directory. Use the same
`measure_hosted_case` function for the two additional placement probes.

```bash
for placement in same switched
do
  measure_hosted_case "a2-${placement}-after" measurements \
    "eight_actor_performance::production_engine_store_captured_actor_${placement}_worker" off \
    --jobs 1 --compiler-workers 2 --foreground-jobs 2 --preparation-jobs 2
done
```

The private `resident-dec21` and `verified-dec21` evidence directories on
swarm-01 retain runner reports, executable hashes, traces and scripts.
The latter includes `qualified` for the intermediate tree, `staged` for
the final code and `placement` for the event joins. The temporary
retention build was `d35607afab`. Its patch and forced collections are
excluded from all timing comparisons. This is production-profile test
evidence. Deployment requires separate frozen bundle qualification.
