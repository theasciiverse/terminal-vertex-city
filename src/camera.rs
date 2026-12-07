use crate::math::Vec3;

/// First-person pinhole camera. World axes: x east, y up, z north. Yaw 0
/// looks east and grows anticlockwise seen from above (towards north).
#[derive(Clone, Copy)]
pub struct Camera {
    pub pos: Vec3,
    pub yaw: f64,
    pub pitch: f64,
    pub view: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    /// 1 / tan(half the vertical field of view).
    pub fov_scale: f64,
    /// Picture width over height.
    pub aspect: f64,
}

/// Eye height above the ground, in metres.
pub const EYE_HEIGHT: f64 = 1.7;

/// Horizontal field of view, whatever the terminal's shape.
pub const HFOV_DEG: f64 = 78.0;

impl Camera {
    pub fn new(pos: Vec3, yaw: f64, pitch: f64, aspect: f64) -> Self {
        let mut cam = Camera {
            pos,
            yaw,
            pitch,
            view: Vec3::new(1.0, 0.0, 0.0),
            right: Vec3::new(0.0, 0.0, -1.0),
            up: Vec3::new(0.0, 1.0, 0.0),
            fov_scale: 1.0,
            aspect: 1.0,
        };
        cam.set_aspect(aspect);
        cam.rebuild_basis();
        cam
    }

    /// Keep the horizontal field of view at `HFOV_DEG` for a picture this
    /// shape.
    pub fn set_aspect(&mut self, aspect: f64) {
        self.aspect = aspect.max(0.1);
        self.fov_scale = self.aspect / (HFOV_DEG.to_radians() * 0.5).tan();
    }

    pub fn rebuild_basis(&mut self) {
        let world_up = Vec3::new(0.0, 1.0, 0.0);
        let flat_view = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        // up x view: facing east, right is south (-z).
        let right = world_up.cross(flat_view).normalize();
        let view = flat_view.rotate_about(right, -self.pitch).normalize();
        let up = view.cross(right).normalize();
        self.view = view;
        self.right = right;
        self.up = up;
    }

    /// Ray direction through normalized device coordinates (x right, y up,
    /// both -1..1).
    #[inline]
    pub fn ray_dir(&self, ndc_x: f64, ndc_y: f64) -> Vec3 {
        (self.view + self.right * (ndc_x * self.aspect / self.fov_scale) + self.up * (ndc_y / self.fov_scale)).normalize()
    }

    /// World point to (ndc x, ndc y, depth along the view axis); `None`
    /// behind the camera. Not clipped to the screen.
    pub fn project(&self, world_pos: Vec3) -> Option<(f64, f64, f64)> {
        let dp = world_pos - self.pos;
        let z = dp.dot(self.view);
        if z <= 0.05 {
            return None;
        }
        Some((dp.dot(self.right) / z * self.fov_scale / self.aspect, dp.dot(self.up) / z * self.fov_scale, z))
    }

    /// As `project`, but `None` outside the field of view too.
    pub fn project_point(&self, world_pos: Vec3) -> Option<(f64, f64)> {
        let (x, y, _) = self.project(world_pos)?;
        if !(-1.0..=1.0).contains(&x) || !(-1.0..=1.0).contains(&y) {
            return None;
        }
        Some((x, y))
    }
}
