//! Resorte amortiguado: da a la isla ese movimiento con un pequeño rebote.

pub struct Spring {
    pub value: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    /// `stiffness` controla la rapidez; `damping` cuánto rebota (menos = más rebote).
    pub fn new(value: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            stiffness,
            damping,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Cambia rapidez y rebote sin cortar el movimiento (sigue desde donde va).
    pub fn retune(&mut self, stiffness: f32, damping: f32) {
        self.stiffness = stiffness;
        self.damping = damping;
    }

    /// Salta a `value` sin animación y queda quieto ahí.
    pub fn reset(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Avanza la simulación `dt` segundos. Devuelve `true` mientras siga en movimiento.
    pub fn step(&mut self, dt: f32) -> bool {
        // Limita saltos grandes (p. ej. si la PC se trabó) y subdivide para estabilidad.
        let mut remaining = dt.min(0.1);
        while remaining > 0.0 {
            let h = remaining.min(1.0 / 240.0);
            let force = self.stiffness * (self.target - self.value) - self.damping * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
            remaining -= h;
        }

        // La tolerancia crece con el tamaño del destino: un resorte que mueve píxeles de pantalla
        // (cientos o miles) no puede acercarse a menos de unas milésimas, porque ahí se acaba
        // la precisión de `f32`. Con un umbral fijo quedaba "moviéndose" para siempre y la isla
        // se redibujaba sin parar.
        let tolerance = 0.0005f32.max(self.target.abs() * f32::EPSILON * 16.0);
        let settled =
            (self.target - self.value).abs() < tolerance && self.velocity.abs() < tolerance * 10.0;
        if settled {
            self.value = self.target;
            self.velocity = 0.0;
        }
        !settled
    }

    /// Como `step`, pero al llegar a 0 cuando ese es el destino se queda ahí, sin rebote: lo que
    /// ya salió de la pantalla no vuelve a asomarse.
    pub fn step_stopping_at_zero(&mut self, dt: f32) -> bool {
        let moving = self.step(dt);
        if self.target == 0.0 && self.value <= 0.0 {
            self.reset(0.0);
            return false;
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::Spring;

    /// La isla se esconde sin volver a asomar su borde, y al aparecer sí rebota.
    #[test]
    fn escondida_no_vuelve_a_asomarse() {
        let mut s = Spring::new(1.0, 300.0, 14.0);
        s.set_target(0.0);
        let mut hidden = false;
        for _ in 0..240 {
            s.step_stopping_at_zero(1.0 / 60.0);
            assert!(!hidden || s.value == 0.0, "se asoma: {}", s.value);
            hidden |= s.value == 0.0;
        }
        assert!(hidden);
        s.set_target(1.0);
        let highest = (0..60).fold(0.0f32, |high, _| {
            s.step_stopping_at_zero(1.0 / 60.0);
            high.max(s.value)
        });
        assert!(highest > 1.0);
    }

    /// Con el resorte de encoger (el de `main.rs`), la isla baja de 1 a 0 sin pasarse de largo
    /// y en menos de un segundo.
    #[test]
    fn encoge_sin_rebote() {
        let mut s = Spring::new(1.0, 110.0, 21.0);
        s.set_target(0.0);
        let (mut t, mut lowest) = (0.0, 1.0f32);
        while s.step(1.0 / 60.0) {
            lowest = lowest.min(s.value);
            t += 1.0 / 60.0;
            assert!(t < 1.5, "no se asienta");
        }
        assert!(lowest > -0.01, "rebota: llega a {lowest}");
        println!("se asienta en {t:.2} s");
    }

    /// El resorte que centra la isla trabaja en píxeles de pantalla: tiene que asentarse
    /// también lejos del cero, en cualquier monitor.
    #[test]
    fn se_asienta_con_destinos_grandes() {
        for center in [300.0f32, 725.0, 1045.0, 1567.0, 2645.0, 5000.0] {
            for i in 0..200 {
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let mut s = Spring::new(center + side * (37.0 + i as f32 * 3.7), 220.0, 23.0);
                s.set_target(center);
                let mut frames = 0;
                while s.step(1.0 / 60.0) {
                    frames += 1;
                    assert!(frames < 180, "no se asienta en {center} (caso {i})");
                }
                assert_eq!(s.value, center);
            }
        }
    }
}
