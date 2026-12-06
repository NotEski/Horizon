//! A terrain hit's looks on a GPU with ray queries: blocks meshed with their quads' looks, written
//! into the store as `ray_terrain_tests` writes them (either layout of the arena) with the look
//! store beside it, and every quad traced on both its triangles through the scene's WGSL. The
//! hit's tint, shade and AO match the material stage. The hit's emission comes from the vertex
//! regardless of the look binding. Needs prepared resources, like the mesher's geometry tests.

use super::*;
use crate::mesher::SHADES;

fn decode(c: f32) -> f32 {
    c.max(0.0).powf(2.2)
}

fn byte(word: u32, i: usize) -> f32 {
    ((word >> (8 * i)) & 255) as f32 / 255.0
}

/// What the material stage's `MaterialInput` has at the point of quad `corners` weighted `w`,
/// whose look is `look`: `[tint.rgb, shade]`, `[shaded_tint.rgb, ao]`, `[emission, ..]`.
pub(in crate::gfx) fn material(
    corners: &[TerrainVertex; 4],
    look: QuadLook,
    w: [f32; 4],
) -> [[f32; 4]; 3] {
    let [x, y] = look.0;
    let code = (x >> 24) & 7;
    let blend = |f: &dyn Fn(usize) -> f32| (0..4).map(|i| f(i) * w[i]).sum::<f32>();
    let color = [0, 1, 2].map(|c| blend(&|i| byte(corners[i].color, c)));
    let tint = match code {
        0 => color,
        _ => [0, 1, 2].map(|c| byte(x, c)),
    };
    let shade = match code {
        1..=7 => SHADES[code as usize - 1],
        _ => 1.0,
    };
    let ao = match code {
        0 => 1.0,
        _ => blend(&|i| byte(y, i)),
    };
    let [r, g, b] = tint.map(decode);
    let [sr, sg, sb] = color.map(decode);
    let emission = (15 - (corners[0].color >> 28)) as f32 / 15.0;
    [
        [r, g, b, decode(shade)],
        [sr, sg, sb, decode(ao)],
        [emission, 0.0, 0.0, 0.0],
    ]
}

/// The scene's own look store (`Unpacker`): made beside the store, a part's looks written into
/// its quads, kept when the store grows, and zeros for a part whose section kept none, in a slot
/// another part's looks were in; gone when the pack's rays stop reading them.
#[test]
fn the_look_store_grows_with_the_store_and_a_part_without_looks_reads_none() {
    let _gpu = crate::gfx::test_gpu::lock();
    let Some((device, queue)) = super::entity_tests::ray_device() else {
        eprintln!("no GPU with ray queries: skipped");
        return;
    };
    // Two quads.
    let mut unpacker = Unpacker::new(&device, 8).unwrap();
    assert!(unpacker.set_looks(&device, true) && !unpacker.set_looks(&device, true));
    let look = |n: u32| QuadLook([n, n + 1]);
    let section = |looks: &[QuadLook]| {
        let mut s = crate::gfx::tests::section(looks.len().max(1) as u32, 0, None);
        s.ray_looks[0] = looks.into();
        s
    };
    let (two, none, one) = (
        section(&[look(1), look(4)]),
        section(&[]),
        section(&[look(7)]),
    );
    let write = |s, first| LookWrite {
        part: ((0, 0, 0), Layer::Solid),
        section: s,
        quads: Layer::Solid.quads(s).max(1),
        first,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    let looks = |u: &Unpacker| u.looks.clone().unwrap();
    let stage = |records: &[QuadLook]| stage_looks(&device, records);
    assert!(write_looks(
        &mut encoder,
        &looks(&unpacker),
        &[write(&two, 0)],
        stage
    ));
    // The larger store retains both records. A refused staging allocation must clear the
    // reused first slot, and an upload with no look must clear the reused last slot.
    assert!(unpacker.fit(&device, &mut encoder, 16, look_buffer));
    assert_eq!(looks(&unpacker).size(), 4 * LOOK);
    assert!(write_looks(
        &mut encoder,
        &looks(&unpacker),
        &[write(&one, 12)],
        stage
    ));
    assert!(!write_looks(
        &mut encoder,
        &looks(&unpacker),
        &[write(&one, 0)],
        |_| None
    ));
    assert!(write_looks(
        &mut encoder,
        &looks(&unpacker),
        &[write(&none, 12), write(&one, 8)],
        stage,
    ));
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4 * LOOK,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_buffer_to_buffer(&looks(&unpacker), 0, &read, 0, 4 * LOOK);
    queue.submit([encoder.finish()]);
    read.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let got: Vec<QuadLook> =
        bytemuck::cast_slice(&read.slice(..).get_mapped_range().unwrap()[..]).to_vec();
    assert_eq!(
        got,
        [QuadLook::default(), look(4), look(7), QuadLook::default()]
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    // Refusing a bigger optional look store leaves room for more geometry.
    assert!(unpacker.fit(&device, &mut encoder, 32, |_, _| None));
    assert_eq!(unpacker.store.size(), 32 * STRIDE);
    assert!(unpacker.looks.is_none());
    queue.submit([encoder.finish()]);
    assert!(unpacker.set_looks(&device, true));
    assert_eq!(looks(&unpacker).size(), 8 * LOOK);
    assert!(unpacker.set_looks(&device, false) && unpacker.looks.is_none());
}

#[test]
fn a_refused_staging_batch_retries_smaller_parts_in_turn() {
    let _gpu = crate::gfx::test_gpu::lock();
    let Some((device, queue)) = super::entity_tests::ray_device() else {
        eprintln!("no GPU with ray queries: skipped");
        return;
    };
    let mut scene = RayScene::new(&device).unwrap();
    scene.set_looks(&device, true);
    let mut sections = Resident::default();
    let parts = [(0, 2), (1, 1), (2, 1)].map(|(x, quads)| {
        let key = (x, 0, 0);
        let part = (key, Layer::Solid);
        let mut section = crate::gfx::tests::section(quads, 0, None);
        section.ray_looks[0] = vec![QuadLook([1, 2]); quads as usize].into();
        sections.insert(key, section);
        assert!(
            scene
                .slots
                .alloc(part, u64::from(quads) * 4, |_| false)
                .is_some()
        );
        part
    });
    let key = (3, 0, 0);
    let part = (key, Layer::Solid);
    let mut section = crate::gfx::tests::section(1, 0, None);
    section.ray_looks[0] = vec![QuadLook([3, 4])].into();
    sections.insert(key, section);
    let (size, blas) = new_blas(&device, 1).unwrap();
    let builds = [Build {
        part,
        s: sections.find(key).unwrap(),
        quads: 1,
        size,
        blas,
        first: scene.slots.alloc(part, 4, |_| false).unwrap(),
    }];
    scene.look_retries.extend(parts);
    let mut sizes = Vec::new();
    for _ in 0..4 {
        let mut encoder = device.create_command_encoder(&Default::default());
        scene.upload_looks(&mut encoder, &sections, &builds, |records| {
            sizes.push(records.len());
            (records.len() == 1)
                .then(|| stage_looks(&device, records))
                .flatten()
        });
        queue.submit([encoder.finish()]);
    }
    assert_eq!(sizes, [4, 1, 2, 1, 1, 1, 1, 1]);
    assert_eq!(scene.look_retries, [parts[0]]);

    let mut encoder = device.create_command_encoder(&Default::default());
    scene.upload_looks(&mut encoder, &sections, &builds, |records| {
        stage_looks(&device, records)
    });
    queue.submit([encoder.finish()]);
    assert!(scene.look_retries.is_empty());
}
