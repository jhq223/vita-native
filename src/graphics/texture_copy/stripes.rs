//! Equivalent RAW32 strips within independently allocated depth planes.
use super::{Address, DepthCommand};
use std::collections::{BTreeMap, BTreeSet};

const TILE_BYTES: usize = 4096;
const STRIDE_MIN: i64 = -32768;
const STRIDE_MAX: i64 = 32767;
const MAX_HEIGHT: usize = 1024;

fn full_tiles(command: &DepthCommand) -> bool {
    command.size[0] == 1024
        && (1..=1024).contains(&command.size[1])
        && command.addresses.iter().all(|a| {
            a.origin == [0; 2]
                && a.stride == TILE_BYTES as i32
                && a.offset.is_multiple_of(TILE_BYTES)
                && a.offset
                    .checked_add(command.size[1] as usize * TILE_BYTES)
                    .is_some()
        })
}

/// `DepthCopies::new` is used only after the context has rejected shared
/// source/destination allocations. Partial commands are ordering barriers;
/// a repeated destination tile starts another segment before that command.
/// Thus every reordered segment has immutable sources and disjoint writes.
pub(super) fn coalesce(commands: Vec<DepthCommand>) -> Vec<DepthCommand> {
    let mut output = Vec::with_capacity(commands.len());
    let mut segment = Vec::new();
    let mut destinations = BTreeSet::new();
    for command in commands {
        let full = full_tiles(&command);
        let overlap = full
            && (0..command.size[1] as usize).any(|row| {
                destinations.contains(&(command.addresses[1].offset + row * TILE_BYTES))
            });
        if !full || overlap {
            flush(&mut segment, &mut output);
            destinations.clear();
        }
        if full {
            for row in 0..command.size[1] as usize {
                destinations.insert(command.addresses[1].offset + row * TILE_BYTES);
            }
            segment.push(command);
        } else {
            output.push(command);
        }
    }
    flush(&mut segment, &mut output);
    output
}

fn fits_stride(value: i64) -> bool {
    (STRIDE_MIN..=STRIDE_MAX).contains(&value)
}

fn stepped(offset: usize, step: i64, row: usize) -> Option<usize> {
    usize::try_from(offset as i128 + step as i128 * row as i128).ok()
}

fn flush(segment: &mut Vec<DepthCommand>, output: &mut Vec<DepthCommand>) {
    if segment.len() <= 1 {
        output.append(segment);
        return;
    }
    let mut remaining = BTreeMap::new();
    for command in segment.iter() {
        for row in 0..command.size[1] as usize {
            let source = command.addresses[0].offset + row * TILE_BYTES;
            let destination = command.addresses[1].offset + row * TILE_BYTES;
            let previous = remaining.insert(destination, (source, command.region));
            debug_assert!(previous.is_none());
        }
    }
    let mut merged = Vec::new();
    while let Some((&destination, &(source, _))) = remaining.first_key_value() {
        let mut best = (1usize, TILE_BYTES as i64, TILE_BYTES as i64, false);
        let upper = destination.saturating_add((-STRIDE_MIN) as usize);
        for (&next_destination, &(next_source, _)) in remaining.range((
            std::ops::Bound::Excluded(destination),
            std::ops::Bound::Included(upper),
        )) {
            let Ok(ds) = i64::try_from(next_source as i128 - source as i128) else {
                continue;
            };
            if !(STRIDE_MIN..=-STRIDE_MIN).contains(&ds) {
                continue;
            }
            let dd = (next_destination - destination) as i64;
            let reverse = if fits_stride(ds) && fits_stride(dd) {
                false
            } else if fits_stride(-ds) && fits_stride(-dd) {
                true
            } else {
                continue;
            };
            let mut count = 2;
            while count < MAX_HEIGHT {
                let Some(s) = stepped(source, ds, count) else {
                    break;
                };
                let Some(d) = stepped(destination, dd, count) else {
                    break;
                };
                if remaining.get(&d).map(|row| row.0) != Some(s) {
                    break;
                }
                count += 1;
            }
            if count > best.0 {
                best = (count, ds, dd, reverse);
            }
        }
        let (count, ds, dd, reverse) = best;
        let start = if reverse { count - 1 } else { 0 };
        let first = stepped(destination, dd, start).expect("validated tile chain");
        let region = remaining[&first].1;
        for row in 0..count {
            let d = stepped(destination, dd, row).expect("validated tile chain");
            let s = stepped(source, ds, row).expect("validated tile chain");
            let removed = remaining.remove(&d).map(|row| row.0);
            debug_assert_eq!(removed, Some(s));
        }
        merged.push(DepthCommand {
            region,
            addresses: [
                Address {
                    offset: stepped(source, ds, start).unwrap(),
                    origin: [0; 2],
                    stride: if reverse { -ds } else { ds } as i32,
                },
                Address {
                    offset: first,
                    origin: [0; 2],
                    stride: if reverse { -dd } else { dd } as i32,
                },
            ],
            size: [1024, count as u32],
        });
    }
    // A pre-existing multi-tile command may already be better than the greedy
    // cover. Never increase SDK calls, nor change equal-cost packet geometry.
    if merged.len() < segment.len() {
        output.extend(merged);
        segment.clear();
    } else {
        output.append(segment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(source: usize, destination: usize) -> DepthCommand {
        DepthCommand {
            region: destination,
            addresses: [source, destination].map(|tile| Address {
                offset: tile * TILE_BYTES,
                origin: [0; 2],
                stride: TILE_BYTES as i32,
            }),
            size: [1024, 1],
        }
    }

    fn execute(commands: &[DepthCommand]) -> Vec<u32> {
        let mut destination = vec![u32::MAX; 64 * 1024];
        for command in commands {
            for y in 0..command.size[1] {
                for x in 0..command.size[0] {
                    let [s, d] = command.addresses.map(|a| {
                        let offset = a.offset as i64
                            + (a.origin[1] + y) as i64 * a.stride as i64
                            + (a.origin[0] + x) as i64 * 4;
                        assert!(offset >= 0 && offset % 4 == 0);
                        (offset / 4) as usize
                    });
                    assert!(s < 64 * 1024 && d < destination.len());
                    destination[d] = s as u32;
                }
            }
        }
        destination
    }

    #[test]
    fn partial_commands_and_overlapping_writes_keep_original_order() {
        let mut partial = tile(10, 0);
        partial.size = [7, 3];
        partial.addresses[0].stride = 128;
        partial.addresses[1].stride = 128;
        for commands in [
            vec![tile(0, 0), partial, tile(1, 1)],
            vec![tile(0, 0), tile(1, 1), tile(2, 0)],
        ] {
            let expected = execute(&commands);
            let merged = coalesce(commands.clone());
            assert_eq!(execute(&merged), expected);
            assert!(merged.len() <= commands.len());
        }
        assert_eq!(coalesce(vec![tile(0, 0), partial, tile(1, 1)]).len(), 3);
        assert_eq!(coalesce(vec![tile(0, 0), tile(1, 1), tile(2, 0)]).len(), 2);
    }

    #[test]
    fn signed_stride_edges_and_repeated_sources_copy_exact_bytes() {
        for (start, step, destination_step, calls) in [
            (3i32, -1i32, 2usize, 1),
            (0, 0, 1, 1),
            (0, 8, 8, 1),
            (24, -8, 8, 4),
            (0, 1, 9, 4),
        ] {
            let commands: Vec<_> = (0..4)
                .map(|i| tile((start + step * i) as usize, i as usize * destination_step))
                .rev()
                .collect();
            let expected = execute(&commands);
            let merged = coalesce(commands);
            assert_eq!(merged.len(), calls);
            assert_eq!(execute(&merged), expected);
            assert!(
                merged
                    .iter()
                    .all(|c| c.addresses.iter().all(|a| fits_stride(a.stride as i64)))
            );
        }
    }

    #[test]
    fn packet_height_limit_and_existing_multi_tile_packets_are_preserved() {
        let commands: Vec<_> = (0..2050).map(|i| tile(i, i)).collect();
        let merged = coalesce(commands);
        assert_eq!(
            merged.iter().map(|c| c.size[1]).collect::<Vec<_>>(),
            [1024, 1024, 2]
        );
        let mut wide = tile(0, 0);
        wide.size[1] = 8;
        let original = vec![wide, tile(30, 30)];
        assert_eq!(coalesce(original.clone()), original);
    }

    #[test]
    fn sparse_mappings_with_partial_and_repeated_writes_match_ordered_raw32() {
        let mut random = 0x3ab40125u32;
        let mut next = || {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            random
        };
        for _ in 0..64 {
            let mut commands = Vec::new();
            for _ in 0..31 {
                let mut command = tile((next() % 64) as usize, (next() % 64) as usize);
                if next().is_multiple_of(5) {
                    command.size = [7, 3];
                    for address in &mut command.addresses {
                        address.origin = [3, 5];
                        address.stride = 128;
                    }
                }
                commands.push(command);
            }
            let expected = execute(&commands);
            let merged = coalesce(commands.clone());
            assert!(merged.len() <= commands.len());
            assert_eq!(execute(&merged), expected);
        }
    }
}
