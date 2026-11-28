//! 把 egui 的一帧画到内存里（纯 CPU），再交给 softbuffer 上屏。
//!
//! `dream-soft-render` 自带的 `render_egui` 会自己构造 `RawInput`，喂不进鼠标键盘事件，
//! 所以这里用它的低层接口（`begin_frame` + `Frame::mesh`）自己接一遍：
//! 上传 egui 的纹理增量 → 三角化 → 逐图元光栅化。

use std::collections::HashMap;

use dream_soft_render::{ClipRect, Color, Error, Mesh, SoftwareRenderer, TextureId, Vertex};

/// egui 纹理 id → 光栅化器纹理 id。
pub struct CpuPainter {
    renderer: SoftwareRenderer,
    textures: HashMap<egui::TextureId, TextureId>,
}

impl Default for CpuPainter {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuPainter {
    pub fn new() -> Self {
        Self {
            renderer: SoftwareRenderer::default(),
            textures: HashMap::new(),
        }
    }

    /// 画画完之后的 RGBA8 像素（预乘）。
    pub fn pixels(&self) -> &[u8] {
        &self.renderer.surface().pixels
    }

    pub fn size(&self) -> (usize, usize) {
        let s = self.renderer.surface();
        (s.width, s.height)
    }

    /// 把一帧 egui 输出画到 surface 上。
    pub fn paint(
        &mut self,
        ctx: &egui::Context,
        output: &mut egui::FullOutput,
        width: usize,
        height: usize,
        pixels_per_point: f32,
    ) -> Result<(), Error> {
        // 1. 纹理增量：字形图集就是从这里来的
        //    egui 0.37 的 set 是「一个纹理可以带多条增量」
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas.iter() {
                let [w, h] = delta.image.size();
                let egui::ImageData::Color(image) = &delta.image;
                let mut bytes = Vec::with_capacity(w * h * 4);
                for px in &image.pixels {
                    // egui 的 Color32 本身就是预乘 alpha，直接摊平
                    bytes.extend_from_slice(&px.to_array());
                }
                match delta.pos {
                    None => {
                        if let Some(old) = self.textures.remove(id) {
                            let _ = self.renderer.free_texture(old);
                        }
                        let tex = self.renderer.create_texture(w, h, &bytes)?;
                        self.textures.insert(*id, tex);
                    }
                    Some([x, y]) => {
                        if let Some(tex) = self.textures.get(id).copied() {
                            self.renderer.update_texture(tex, x, y, w, h, &bytes)?;
                        }
                    }
                }
            }
        }

        // 2. 三角化
        let shapes = std::mem::take(&mut output.shapes);
        let primitives = ctx.tessellate(shapes, pixels_per_point);

        // 3. 逐图元光栅化
        let mut frame = self.renderer.begin_frame(width, height)?;
        frame.clear(Color::from_rgba_premultiplied(0x1b, 0x1b, 0x1b, 255));
        let mut vertices: Vec<Vertex> = Vec::new();
        for primitive in &primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
                continue; // 没有自定义绘制回调
            };
            if mesh.indices.is_empty() {
                continue;
            }
            vertices.clear();
            vertices.reserve(mesh.vertices.len());
            for v in &mesh.vertices {
                vertices.push(Vertex::new(
                    [v.pos.x * pixels_per_point, v.pos.y * pixels_per_point],
                    [v.uv.x, v.uv.y],
                    Color::from_rgba_premultiplied(
                        v.color.r(),
                        v.color.g(),
                        v.color.b(),
                        v.color.a(),
                    ),
                ));
            }
            let clip = clip_to_pixels(primitive.clip_rect, pixels_per_point, width, height);
            let texture = self.textures.get(&mesh.texture_id).copied();
            frame.mesh(
                Mesh {
                    vertices: &vertices,
                    indices: &mesh.indices,
                    texture,
                },
                clip,
            )?;
        }

        // 4. 释放 egui 不再用的纹理（顺便把增量清空，否则 TexturesDelta 的 Drop 会 panic）
        for id in &output.textures_delta.free {
            if let Some(tex) = self.textures.remove(id) {
                let _ = self.renderer.free_texture(tex);
            }
        }
        output.textures_delta.clear();

        Ok(())
    }
}

fn clip_to_pixels(rect: egui::Rect, ppp: f32, width: usize, height: usize) -> ClipRect {
    let clamp_x = |v: f32| (v.max(0.0) as u32).min(width as u32);
    let clamp_y = |v: f32| (v.max(0.0) as u32).min(height as u32);
    ClipRect::new(
        clamp_x((rect.min.x * ppp).floor()),
        clamp_y((rect.min.y * ppp).floor()),
        clamp_x((rect.max.x * ppp).ceil()),
        clamp_y((rect.max.y * ppp).ceil()),
    )
}
