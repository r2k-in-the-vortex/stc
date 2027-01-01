# Value transfer regression matrix

Run from the repository root with Clang available. The representative
tests run in the ordinary suites. Run the full matrices before acceptance.

```powershell
cargo test --locked -p stc-sema --test transfer_matrix -- --include-ignored --nocapture
cargo test --locked -p stc-driver --test module_cli native_matrix -- --include-ignored --nocapture
cargo test --locked -p stc-codegen --test transfer_inventory
```

## Native walkthrough

Build the compiler and runtime from the same revision. The
[execution harness](../../crates/stc-driver/tests/execution.rs) builds ST
sources with Clang and checks snapshots. The first two tests use the same
[assignment fixture](../../crates/stc-driver/tests/fixtures/value_transfer/assignment.st).

```powershell
cargo test --locked -p stc-driver --test execution -- `
  assignment_widens_before_writing_each_destination `
  call_outputs_widen_before_writing_each_destination `
  call_outputs_commit_in_binding_order_and_stop_on_range_trap `
  split_inout_views program_connections_convert_on_first_and_later_scans
```

| Scenario | What to look for |
| --- | --- |
| Assignment and copy-out | Seed DINT storage with 65536. Copy INT −2 by assignment and through FB, FUNCTION and METHOD outputs. A partial two-byte store would produce 131070. Every destination must read −2. |
| Output trap | Bind C, B, A in that order. C sets Head to −2. B tries to write 40000 outside −32768..32767. The process exits with code 4 and a RANGE trap. Bad stays 7 and the later Tail stays 12345. |
| Writable alias | Inside Update, write −2 through A.X and read global P.X before returning. Observed and AfterCall must both be −2. Check the sibling P.Y is 42. |
| PROGRAM connection | Connect V := Seed and Y => LastOutput. Both input and output are −2 on scan one and −1 on scan two. This checks the input copy before each call and the output copy afterwards. |

See [upgrade guidance](../../USER-GUIDE.md#upgrading-projects-that-move-values-between-types)
for diagnostics, writable parameter conventions and deployment.

## Reading the results

[expectations.rs](expectations.rs) specifies 29 elementary types without
importing the compiler. Of 841 ordered pairs, 74 allow implicit transfer
including identity, 189 require explicit conversion and 578 have no
conversion. The semantic suite checks the distinction and diagnostic
locations. For each of ten value routes it expects 74 successes and 767
rejections. For each of three in-out routes it expects 29 exact bindings
and rejects the other 812. PROGRAM in-out call binding is inapplicable.

The promotion matrix checks all 64 ordered integer pairs. It inspects
both operands of arithmetic and comparison expressions, checks MAX
and rejects signed with ULINT. Other focused tests cover selector arguments,
literal context, folding and execution.

The native suite exercises the 74 accepted pairs and all 38 explicit-only
integer pairs. For those 38 it puts the cast in the ST expression or
producer. No invalid implicit transfer is executed. It compares assignment,
FUNCTION input and FUNCTION output against independent storage bytes in
debug and optimized modules. Each scan starts with nonzero destination and
guard bytes. A range trap must leave all bytes intact. This is not a native
cross product of every route. Other explicit conversion families are
outside this native matrix.

| Inventory route | Additional coverage or restriction |
| --- | --- |
| Assignment and results | Semantic assignment and FUNCTION result, native assignment, method bodies in dispatch tests |
| Inputs and defaults | FUNCTION, METHOD, FB and PROGRAM inputs, omitted inputs in `implicit_transfers_use_declared_storage` |
| Function and method outputs | Both semantic directions, native FUNCTION output and `call_outputs_dispatch_and_preserve_neighbors` |
| FB outputs | Semantic FB output, native `call_outputs_scalar_matrix` and packed, negated and standard FB cases |
| PROGRAM | Both semantic directions, first and later scans and traps bracketing invocation |
| Initializers | `implicit_transfer` and `const_eval` cover typed constants, defaults and constraints. Dynamic sources are inapplicable to constant declarations. |
| FOR | Integer controls only. `implicit_transfer` mutates each operand and `execution` tests range and increment overflow. |
| I/O | Mapped and direct image tests check widths, neighboring bits and read-only inputs. Only address-compatible storage applies. |
| References and pointers | `alias_transfer`, C pointer harness and host-supplied unaligned reference offset. Descriptor rebinding requires compatible targets. |
| Aliases and configuration | FUNCTION, METHOD and FB in-out matrix, split views, activation and rollback, external and access declarations |
| Aggregates | Same-kind strings in matrix. Layout, capacity, split roots, object and copy isolation tests cover non-elementary types separately. |
| Raw operations and ABI | IR operand mutants, raw site inventory and C scalar export harness. Internal metadata has no ST conversion pair. |

## Raw operation review

[raw-sites.txt](raw-sites.txt) records normalized expressions by source
file and function. Review each change to the list. Use `store_payload`
with the destination layout for ST data. The source scan is a review aid
for existing IR builder spellings. It does not establish pointer provenance
or replace HIR validation.

- `ir.rs` owns the LLVM instruction formatting and checked store primitive.
- `call.rs` initializes omitted arguments and scratch space and dispatches
  through the checked callable ABI.
- `expr.rs` handles runtime services, traps and power helper scratch values.
- `oop.rs`, `place/alias.rs` and `reference.rs` construct or inspect object,
  interface and reference descriptors and dispatch calls. The FB table
  copy duplicates pointer slots for one invocation.
- `place.rs` handles records, zero-filled scratch space, string buffers,
  counters, length fields and test services. String copies use code-unit
  counts and destination capacity checks.
- `stdlib.rs` calls the runtime service for the standard FB.
- `unit.rs` handles zero initialization, record and module pointers,
  coverage, retain bytes with an identical leaf layout, runtime services
  and ABI dispatch including export wrappers.
