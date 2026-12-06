use super::*;
use mod_api::*;

#[test]
fn registry_fragments_refuse_oversize_reordered_duplicate_and_truncated_transfers() {
    let data = vec![1; CHUNK_DATA + 3];
    let parts: Vec<_> = chunks(&data).unwrap().collect();
    let mut assembly = Assembly::default();
    assert!(assembly.push(&parts[1]).is_err());
    assert!(assembly.push(&parts[0]).unwrap().is_none());
    assert!(assembly.push(&parts[0]).is_err());
    assert!(assembly.pending.is_none());
    let mut oversized = parts[0].clone();
    oversized[4..8].copy_from_slice(&((MAX_SNAPSHOT_BYTES + 1) as u32).to_le_bytes());
    assert!(assembly.push(&oversized).unwrap_err().contains("64 MiB"));
    let mut truncated = parts[0].clone();
    truncated.pop();
    assert!(assembly.push(&truncated).is_err());
    assert!(assembly.pending.is_none());
    assert!(assembly.push(&parts[0]).unwrap().is_none());
    assert_eq!(assembly.push(&parts[1]).unwrap(), Some(data));
    assert!(
        assembly.push(&parts[1]).is_err(),
        "a completed transfer cannot be replayed from its tail"
    );
    let larger = vec![2; 2 * CHUNK_DATA + 3];
    let mut changed: Vec<_> = chunks(&larger).unwrap().collect();
    assert!(assembly.push(&changed[0]).unwrap().is_none());
    changed[1][4..8].copy_from_slice(&((larger.len() + 1) as u32).to_le_bytes());
    assert!(
        assembly.push(&changed[1]).is_err(),
        "the declared total cannot change mid-transfer"
    );
}
