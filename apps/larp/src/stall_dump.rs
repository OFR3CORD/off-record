//! What a stall's stack dump adds for a thread that runs title code (one
//! that does not wait: its top frame is the title's): its registers, the
//! bytes each register points at, and, inside a loop the build's hooks name
//! (`larp_game::hooks::NodeChain`), the chain of nodes that loop walks:
//! where it starts, the indices it visits, and whether they close a cycle.
//! A hang where a thread spins over corrupted data then arrives with the
//! data, on any channel, at no cost before the stall (the dump runs only
//! when no frame has begun for 20 s).
//!
//! Memory is read with `ReadProcessMemory` on this process, so an address
//! that is not mapped reads as nothing instead of faulting the dumper.

use std::sync::OnceLock;

use larp_game::hooks::NodeChain;
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, ReadProcessMemory};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The image's base and size, and the build's chains.
static IMAGE: OnceLock<(usize, usize, &'static [NodeChain])> = OnceLock::new();

/// Steps a chain is followed at most.
const MOST_STEPS: usize = 4096;
/// Indices of a chain printed, and nodes of a cycle printed in full.
const PATH_SHOWN: usize = 48;
const CYCLE_SHOWN: usize = 16;

/// Reads `N` bytes at `address`, if they are all readable.
fn read<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    let mut got = 0usize;
    // SAFETY: reads this process's memory into a local buffer; an unmapped
    // or unreadable address fails the call instead of faulting.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address as *const _,
            bytes.as_mut_ptr().cast(),
            N,
            &mut got,
        )
    };
    (ok != 0 && got == N).then_some(bytes)
}

fn read_u64(address: usize) -> Option<u64> {
    read::<8>(address).map(u64::from_le_bytes)
}

fn read_u32(address: usize) -> Option<u32> {
    read::<4>(address).map(u32::from_le_bytes)
}

fn read_u16(address: usize) -> Option<u16> {
    read::<2>(address).map(u16::from_le_bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The general registers in x86 numbering.
fn registers(c: &CONTEXT) -> [u64; 16] {
    [
        c.Rax, c.Rcx, c.Rdx, c.Rbx, c.Rsp, c.Rbp, c.Rsi, c.Rdi, c.R8, c.R9, c.R10, c.R11, c.R12,
        c.R13, c.R14, c.R15,
    ]
}

const NAMES: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];

/// Has the stall's dump look at threads in the title's image at `base`
/// (and its chains, if the build has any). Call once the image is mapped.
pub fn install(blake3_hex: &str, base: usize) {
    // The image's size from its own headers (SizeOfImage at +0x50 of the NT
    // headers).
    let size = read_u32(base + 0x3C)
        .and_then(|nt| read_u32(base + nt as usize + 0x50))
        .map_or(0, |s| s as usize);
    if size == 0 {
        tracing::warn!(
            "stall dump: the title image's size could not be read; running threads are not looked at"
        );
        return;
    }
    let chains = larp_game::hooks::hooks(blake3_hex).map_or(&[][..], |h| h.stall_chains);
    let _ = IMAGE.set((base, size, chains));
    larp_loader::inspect_at_dump(inspect);
    tracing::debug!(
        "stall dump: threads running title code get their registers and data ({} chains known)",
        chains.len()
    );
}

fn inspect(_thread: u32, c: &CONTEXT) {
    let Some(&(base, size, chains)) = IMAGE.get() else {
        return;
    };
    let rip = c.Rip as usize;
    if !(base..base + size).contains(&rip) {
        return;
    }
    let at = rip - base;
    let regs = registers(c);
    eprintln!(
        "    running title code at +{at:#x}; registers: {} rip {:#x} rflags {:#x}",
        regs.iter()
            .zip(NAMES)
            .map(|(v, n)| format!("{n} {v:#x}"))
            .collect::<Vec<_>>()
            .join(" "),
        c.Rip,
        c.EFlags
    );
    for (v, n) in regs.iter().zip(NAMES) {
        let v = *v as usize;
        if n == "rsp" {
            if let Some(b) = read::<64>(v) {
                eprintln!("      [rsp] {}", hex(&b));
            }
        } else if v >= 0x10000
            && let Some(b) = read::<32>(v)
        {
            let place = if (base..base + size).contains(&v) {
                format!(" (title+{:#x})", v - base)
            } else {
                String::new()
            };
            eprintln!("      [{n}]{place} {}", hex(&b));
        }
    }
    for chain in chains.iter().filter(|ch| (ch.from..ch.to).contains(&at)) {
        walk(
            chain,
            base,
            regs[usize::from(chain.node_register & 15)] as usize,
        );
    }
}

/// Follows `chain` from the node at `node` and prints what it finds.
fn walk(chain: &NodeChain, base: usize, node: usize) {
    let array = read_u64(base + chain.array).unwrap_or(0) as usize;
    let count = read_u32(base + chain.count).unwrap_or(0) as usize;
    let bound = read_u16(base + chain.bound).map_or(0, usize::from);
    let globals = chain
        .globals
        .iter()
        .map(|&g| {
            format!(
                "+{g:#x}: {}",
                read::<8>(base + g).map_or_else(|| "unreadable".into(), |b| hex(&b))
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    eprintln!(
        "    chain of {}: array {array:#x} (title+{:#x}), {count} nodes, bound {bound}, start node at {node:#x}; {globals}",
        chain.name, chain.array
    );
    if array == 0
        || node < array
        || (node - array) % chain.stride != 0
        || (node - array) / chain.stride >= count.max(1)
    {
        eprintln!("      the start node is not a node of the array");
        return;
    }
    let mut index = (node - array) / chain.stride;
    let mut path = vec![index];
    let mut seen = vec![u16::MAX; count.min(1 << 16)];
    if let Some(s) = seen.get_mut(index) {
        *s = 0;
    }
    let end = loop {
        let Some(next) = read_u16(array + index * chain.stride + chain.link).map(usize::from)
        else {
            break format!("node {index}'s link is unreadable");
        };
        if next >= bound {
            break format!("ends at index {next} (at or past the bound {bound}): no cycle now");
        }
        if next >= count {
            break format!("index {next} is past the node count {count}");
        }
        if seen[next] != u16::MAX {
            let first = usize::from(seen[next]);
            let cycle = &path[first..];
            let nodes = cycle
                .iter()
                .take(CYCLE_SHOWN)
                .map(|&i| {
                    let bytes = read::<20>(array + i * chain.stride);
                    format!(
                        "{i}: {}",
                        bytes.map_or_else(
                            || "unreadable".into(),
                            |b| hex(&b[..chain.stride.min(20)])
                        )
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ");
            break format!(
                "LOOPS: index {next} again after {} steps, a cycle of {} nodes; its nodes: {nodes}",
                path.len(),
                cycle.len()
            );
        }
        if path.len() >= MOST_STEPS {
            break format!("still going after {MOST_STEPS} steps");
        }
        seen[next] = path.len() as u16;
        path.push(next);
        index = next;
    };
    let shown = path
        .iter()
        .take(PATH_SHOWN)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    eprintln!(
        "      path ({} nodes){}: {shown}; {end}",
        path.len(),
        if path.len() > PATH_SHOWN {
            ", the first shown"
        } else {
            ""
        }
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_is_found_and_a_proper_chain_ends() {
        // Five 20-byte nodes; links at +2. 0 -> 1 -> 2 -> 1 (a cycle), and
        // 3 -> 9 (past the bound 8).
        let mut nodes = [[0u8; 20]; 5];
        for (i, next) in [(0, 1u16), (1, 2), (2, 1), (3, 9)] {
            nodes[i][2..4].copy_from_slice(&next.to_le_bytes());
        }
        let array = nodes.as_ptr() as usize;
        // A fake image: the array pointer at +0, the count at +8, the
        // bound at +0x10.
        let mut image = [0u8; 0x20];
        image[..8].copy_from_slice(&(array as u64).to_le_bytes());
        image[8..12].copy_from_slice(&5u32.to_le_bytes());
        image[0x10..0x12].copy_from_slice(&8u16.to_le_bytes());
        let base = image.as_ptr() as usize;
        let chain = NodeChain {
            name: "test",
            from: 0,
            to: 1,
            array: 0,
            stride: 20,
            link: 2,
            count: 8,
            bound: 0x10,
            node_register: 2,
            globals: &[0x18],
        };
        // Both just print; reaching the end without a fault or a hang is
        // the test (and the cycle's line can be seen with --nocapture).
        walk(&chain, base, array);
        walk(&chain, base, array + 3 * 20);
        walk(&chain, base, array + 7);
        assert_eq!(read_u16(array + 2 * 20 + 2), Some(1));
        assert_eq!(read::<8>(0), None);
    }
}
