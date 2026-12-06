//! `RaidCommand`: `/raid start|stop|check|spawnleader|setomen|glow|sound`.
use super::{Game, R, Text, err};
use horizon_client::{
    command::{Arg, Context},
    mobs::raider,
};
use horizon_core::random::RandomSource;

impl Game<'_> {
    pub(in crate::game) fn cmd_raid(&mut self, id: &str, ctx: &Context) -> R<i32> {
        let Some(player) = self.player.as_ref().map(|p| p.position) else {
            return Ok(0);
        };
        let at = [
            player.x.floor() as i32,
            player.y.floor() as i32,
            player.z.floor() as i32,
        ];
        let fail = |game: &mut Self, message: &str| {
            game.command_failure(Text::literal(message));
        };
        match id {
            "raid.start" => {
                if self.raiding_nearby(at).is_some() {
                    fail(self, "Raid already started close by");
                    return Ok(-1);
                }
                let level = Self::int(ctx, "omenlvl").unwrap_or(0);
                match self.raid_command_create(at, level) {
                    true => self.feedback(Text::literal("Created a raid in your local village")),
                    false => fail(self, "Failed to create a raid in your local village"),
                }
                Ok(1)
            }
            "raid.stop" => match self.raiding_nearby(at) {
                Some(raid) => {
                    self.raid_command_stop(raid);
                    self.feedback(Text::literal("Stopped raid"));
                    Ok(1)
                }
                None => {
                    fail(self, "No raid here");
                    Ok(-1)
                }
            },
            // RaidCommand.getRaid is getRaidAt: a raid still counting down
            // to its first wave is found too (#11372).
            "raid.check" => match self.raiding_nearby(at) {
                Some(raid) => {
                    self.feedback(Text::literal("Found a started raid!"));
                    let status = self.raid_status_text(raid);
                    self.feedback(Text::literal(&status));
                    Ok(1)
                }
                None => {
                    fail(self, "Found no started raids");
                    Ok(0)
                }
            },
            "raid.spawnleader" => {
                let kind = "minecraft:pillager";
                match self.spawn_mob(
                    kind,
                    [player.x, player.y, player.z],
                    true,
                    super::super::creatures::SpawnSite::Finalizing(
                        horizon_client::mobs::spawn_rules::Reason::Command,
                    ),
                ) {
                    Some(id) => {
                        if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
                            raider::set_patrol_leader(m, true);
                            raider::finalize(m, raider::Reason::Other);
                        }
                        self.feedback(Text::literal("Spawned a raid captain"));
                        Ok(1)
                    }
                    None => {
                        fail(self, "Pillager failed to spawn");
                        Ok(0)
                    }
                }
            }
            "raid.setomen" => {
                let level = Self::int(ctx, "level").unwrap_or(0);
                let Some(raid) = self.raiding_nearby(at) else {
                    fail(self, "No raid found here");
                    return Ok(1);
                };
                if level > horizon_client::raid::MAX_OMEN_LEVEL {
                    fail(
                        self,
                        &format!(
                            "Sorry, the max raid omen level you can set is {}",
                            horizon_client::raid::MAX_OMEN_LEVEL
                        ),
                    );
                } else {
                    let before = self.raid_set_omen(raid, level);
                    self.feedback(Text::literal(format!(
                        "Changed village's raid omen level from {before} to {level}"
                    )));
                }
                Ok(1)
            }
            "raid.glow" => {
                if let Some(raid) = self.raiding_nearby(at) {
                    self.raid_glow(raid);
                }
                Ok(1)
            }
            // RaidCommand.playSound: only for the text "local", at volume 2,
            // with a seed from the level's random (playSeededSound).
            "raid.sound" => {
                // ComponentArgument: `local`, "local" and 'local' are all the
                // text "local".
                let kind = match ctx.get("type") {
                    Some(Arg::Str(s)) => s.trim(),
                    _ => "",
                };
                if matches!(kind, "local" | "\"local\"" | "'local'") {
                    let seed = self.world.random.next_long();
                    let at = [player.x + 5.0, player.y, player.z];
                    self.audio.play_seeded(
                        "minecraft:event.raid.horn",
                        Some(at),
                        2.0,
                        1.0,
                        seed,
                        None,
                    );
                }
                Ok(1)
            }
            _ => Err(err("commands.help.failed", &[])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Game;
    use crate::game::native_entity_refs::tests::with_game;
    use horizon_client::{command::vanilla, motion::PlayerMotion};
    use horizon_core::geometry::Vec3;

    /// Runs a line of the dev tree (`/raid` is registered only there).
    fn run_dev(game: &mut Game<'_>, line: &str) -> i32 {
        let d = vanilla::build_with(true);
        let parse = d.parse(line, &game.ui.registries);
        let (ctx, _) = parse.executable().expect(line);
        let (ctx, root) = (ctx.clone(), parse.context.clone());
        game.run_chain(&root, &ctx).expect(line)
    }

    /// #15334: a killed captain drops `Raid.getOminousBannerInstance`, not a
    /// plain white banner. Expected values are vanilla's
    /// `Raid.getBannerComponentPatch` (26.3).
    #[test]
    #[ignore = "daily"]
    fn a_killed_captain_drops_the_ominous_banner_it_wears() {
        use horizon_core::nbt::Tag;
        let ominous_patch = || {
            let layer = |pattern: &str, color: &str| {
                Tag::compound([
                    ("pattern", Tag::String(pattern.into())),
                    ("color", Tag::String(color.into())),
                ])
            };
            [
                (
                    "minecraft:banner_patterns",
                    Tag::List(vec![
                        layer("minecraft:rhombus", "cyan"),
                        layer("minecraft:stripe_bottom", "light_gray"),
                        layer("minecraft:stripe_center", "gray"),
                        layer("minecraft:border", "light_gray"),
                        layer("minecraft:stripe_middle", "black"),
                        layer("minecraft:half_horizontal", "light_gray"),
                        layer("minecraft:circle", "light_gray"),
                        layer("minecraft:border", "black"),
                    ]),
                ),
                (
                    "minecraft:tooltip_display",
                    Tag::compound([(
                        "hidden_components",
                        Tag::List(vec![Tag::String("minecraft:banner_patterns".into())]),
                    )]),
                ),
                (
                    "minecraft:item_name",
                    Tag::compound([(
                        "translate",
                        Tag::String("block.minecraft.ominous_banner".into()),
                    )]),
                ),
                ("minecraft:rarity", Tag::String("uncommon".into())),
            ]
        };
        let check = |wrong: &mut Vec<String>, what: &str, stack: &horizon_client::items::ItemStack| {
            if &*stack.item != "minecraft:white_banner" || stack.count != 1 {
                wrong.push(format!("{what}: {} x{}", stack.item, stack.count));
            }
            let components = horizon_client::item_data::encode_components(stack);
            for (key, want) in ominous_patch() {
                let got = components.as_ref().and_then(|c| c.get(key));
                if got != Some(&want) {
                    wrong.push(format!("{what}: {key} is {got:?}"));
                }
            }
            // What draws the stack (its icon, the item entity) and what
            // washing, the loom and shields read: the layers themselves.
            let layers = horizon_client::banner::layers(stack).len();
            if layers != 8 {
                wrong.push(format!("{what}: {layers} layers in memory"));
            }
        };

        with_game(|game| {
            let mut wrong = Vec::new();
            game.player = Some(PlayerMotion::new(game.motion, Vec3::new(0.5, 64.0, 0.5)).unwrap());
            game.ui.registries.permission = 4;
            run_dev(game, "raid spawnleader");
            let captain = game
                .mobs
                .iter()
                .find(|m| &*m.kind.id == "minecraft:pillager")
                .expect("the captain");
            // PatrollingMonster.finalizeSpawn: setItemSlot(HEAD, the banner), as
            // getItemBySlot reads it and as SetEquipment sends it.
            let head = horizon_items::equipment::HEAD;
            let worn = captain.extra.slot_stack(head).cloned().expect("a head stack");
            check(&mut wrong, "worn", &worn);
            let read = horizon_client::mobs::finalize::item_stack(captain, head).expect("a head stack");
            check(&mut wrong, "read", &read);
            let before = game.dropped.len();
            assert!(game.run_command("kill @e[type=minecraft:pillager]"));
            let banners: Vec<_> = game
                .dropped
                .iter()
                .skip(before)
                .filter(|e| &*e.stack.item == "minecraft:white_banner")
                .map(|e| e.stack.clone())
                .collect();
            assert_eq!(banners.len(), 1, "the head drop (chance 2.0)");
            check(&mut wrong, "dropped", &banners[0]);
            assert!(wrong.is_empty(), "{wrong:#?}");
        });
    }
}
