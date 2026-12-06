//! Local particle and firework requests from native client hooks.
use super::Game;
use horizon_client::particles::ParticleOptions;
use mod_api::{FireworksRequest, client::particles::PositionSource};

/// The most explosions one `create_fireworks` request draws (a crafted rocket holds at
/// most 7 stars; a mod's show can be larger).
const MAX_FIREWORK_EXPLOSIONS: usize = 256;

fn finite_options(options: &ParticleOptions) -> bool {
    options.color.into_iter().all(f32::is_finite)
        && options.to_color.into_iter().all(f32::is_finite)
        && options.scale.is_finite()
        && options
            .trail
            .as_ref()
            .is_none_or(|(at, _)| at.iter().all(|v| v.is_finite()))
        && options
            .geyser
            .is_none_or(|(_, impulse)| impulse.is_finite())
        && options.vibration.as_ref().is_none_or(|(source, at, _)| {
            at.iter().all(|v| v.is_finite())
                && match source {
                    PositionSource::Block(_) => true,
                    PositionSource::Entity { y_offset, .. } => y_offset.is_finite(),
                    _ => false,
                }
        })
}

impl Game<'_> {
    /// `ClientLevel.addParticle`: request one particle in this client's loaded world.
    /// Options and provider input slots pass through unchanged, including encoded
    /// color or size values in `velocity`. Normal distance, settings and population
    /// limits still apply. True means submitted, not necessarily visible: an unknown
    /// provider or missing sprite set draws nothing. False on a server, without a
    /// client player/level, or for non-finite numeric input. API @API:client_particles@.
    pub(super) fn add_particle(
        &mut self,
        options: &ParticleOptions,
        at: [f64; 3],
        velocity: [f64; 3],
    ) -> bool {
        if !self.native_window()
            || self.player.is_none()
            || !at.into_iter().all(f64::is_finite)
            || !velocity.into_iter().all(f64::is_finite)
            || !finite_options(options)
        {
            return false;
        }
        self.particles.add(options, at, velocity);
        true
    }
    /// `ClientLevel.createFireworks`: queue a firework's explosions in this client's loaded
    /// world through the starter a bursting rocket uses, its blast and twinkle sounds gated by
    /// `audible` as a rocket's by its silence. No entity, no damage, nothing on the server.
    /// True means queued; false on a server, without a client player/level, for non-finite
    /// input or for more than [`MAX_FIREWORK_EXPLOSIONS`] explosions. API @API:client_fireworks@.
    pub(super) fn create_fireworks(&mut self, request: &FireworksRequest) -> bool {
        use super::api_values::TryIntoEngine;
        if !self.native_window()
            || self.player.is_none()
            || !request
                .at
                .into_iter()
                .chain(request.velocity)
                .all(f64::is_finite)
            || request.explosions.len() > MAX_FIREWORK_EXPLOSIONS
        {
            return false;
        }
        let Ok(explosions) = request
            .explosions
            .iter()
            .map(|explosion| explosion.try_into_engine(&()))
            .collect();
        let camera = self.eye_position().unwrap_or(request.at);
        self.particles.fireworks(
            request.at,
            request.velocity,
            explosions,
            camera,
            request.audible,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_client::particles::ParticleType;
    

    #[test]
    fn nonfinite_nested_particle_parameters_are_rejected() {
        let good = ParticleOptions::simple(ParticleType::Smoke);
        assert!(finite_options(&good));
        let mut bad = good.clone();
        bad.to_color[0] = f32::NAN;
        assert!(!finite_options(&bad));
        bad = good.clone();
        bad.trail = Some(([f64::INFINITY, 0.0, 0.0], 3));
        assert!(!finite_options(&bad));
        bad = good.clone();
        bad.geyser = Some((1, f32::NAN));
        assert!(!finite_options(&bad));
        bad = good;
        bad.vibration = Some((
            PositionSource::Entity {
                id: 1,
                y_offset: f32::NAN,
            },
            [0.0; 3],
            3,
        ));
        assert!(!finite_options(&bad));
        bad.vibration = Some((PositionSource::Block([0; 3]), [0.0, f64::NAN, 0.0], 3));
        assert!(!finite_options(&bad));
    }

}
