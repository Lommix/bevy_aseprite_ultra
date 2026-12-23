use crate::{error::AsepriteError, slice::NinePatchBehavior};
use aseprite_loader::{
    binary::chunks::tags::AnimationDirection,
    loader::{AsepriteFile, LayerSelection},
};
use bevy::{
    asset::{io::Reader, AssetLoader, AssetPath, LoadContext, RenderAssetUsages},
    image::ImageSampler,
    platform::collections::{HashMap, HashSet},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    sprite::Anchor,
};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use uuid::Uuid;

pub struct AsepriteLoaderPlugin;
impl Plugin for AsepriteLoaderPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<Aseprite>();
        app.register_asset_loader(AsepriteLoader::default());
    }
}

//@todo: if this can be serialized, we basicly have a intermediate binary
//represantion and can make use of the asset prepocessor. No longer need
//to ship or bundle aseprite binaries into your release.
#[derive(Asset, Default, TypePath, Debug)]
#[cfg_attr(feature = "asset_processing", derive(Serialize, Deserialize))]
pub struct Aseprite {
    pub slices: HashMap<String, SliceMeta>,
    pub tags: HashMap<String, TagMeta>,
    pub frame_durations: Vec<std::time::Duration>,
    #[cfg_attr(feature = "asset_processing", serde(skip))]
    pub atlas_layout: Handle<TextureAtlasLayout>,
    #[cfg_attr(feature = "asset_processing", serde(skip))]
    pub atlas_image: Handle<Image>,
    pub(crate) frame_indicies: Vec<usize>,
}

impl Aseprite {
    pub fn get_atlas_index(&self, frame: usize) -> usize {
        if self.frame_indicies.len() <= frame {
            return self.frame_indicies.last().cloned().unwrap_or_default();
        }
        self.frame_indicies[frame]
    }
}

#[derive(Debug)]
#[cfg_attr(feature = "asset_processing", derive(Serialize, Deserialize))]
pub struct TagMeta {
    #[cfg_attr(feature = "asset_processing", serde(with = "AnimationDirectionDef"))]
    pub direction: AnimationDirection,
    pub range: std::ops::RangeInclusive<u16>,
    pub repeat: u16,
}

#[cfg(feature = "asset_processing")]
#[derive(Serialize, Deserialize)]
#[serde(remote = "AnimationDirection")]
enum AnimationDirectionDef {
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
    Unknown(u8),
}

#[derive(Debug)]
#[cfg_attr(feature = "asset_processing", derive(Serialize, Deserialize))]
pub struct SliceKeyMeta {
    pub frame: usize,
    pub rect: Rect,
    pub pivot: Option<Vec2>,
    pub nine_patch: Option<Vec4>,
}

#[derive(Debug)]
#[cfg_attr(feature = "asset_processing", derive(Serialize, Deserialize))]
pub struct SliceMeta {
    pub rect: Rect,
    pub atlas_id: usize,
    pub pivot: Option<Vec2>,
    pub nine_patch: Option<Vec4>,
    pub keys: Vec<SliceKeyMeta>,
}

impl From<&SliceMeta> for Anchor {
    fn from(value: &SliceMeta) -> Self {
        match value.pivot {
            Some(pivot) => {
                let size = value.rect.size();
                let uv = (pivot.min(size).max(Vec2::ZERO) / size) - Vec2::new(0.5, 0.5);
                Anchor(uv * Vec2::new(1.0, -1.0))
            }
            None => Anchor::CENTER,
        }
    }
}

impl SliceMeta {
    pub fn texture_slicer(&self, nine_patch_behavior: NinePatchBehavior) -> Option<TextureSlicer> {
        match nine_patch_behavior {
            NinePatchBehavior::Auto => self.nine_patch.map(nine_patch_to_texture_slicer),
            NinePatchBehavior::Enabled => {
                if self.nine_patch.is_none() {
                    warn!("nine patch requested, but none available");
                }
                self.nine_patch.map(nine_patch_to_texture_slicer)
            }
            NinePatchBehavior::Disabled => None,
        }
    }
}

fn nine_patch_to_texture_slicer(nine_patch: Vec4) -> TextureSlicer {
    TextureSlicer {
        border: [nine_patch.x, nine_patch.y, nine_patch.z, nine_patch.w].into(),
        center_scale_mode: SliceScaleMode::Stretch,
        sides_scale_mode: SliceScaleMode::Stretch,
        max_corner_scale: 1.0,
    }
}

#[derive(Default, TypePath)]
pub struct AsepriteLoader {
    requested_variants: Mutex<HashMap<AssetPath<'static>, HashSet<Vec<String>>>>,
}

/// Selects which layers are rendered into the atlas on load.
///
/// The selection is part of the loader settings, therefore it is configurable
/// per asset:
///
/// ```no_run
/// use bevy::prelude::*;
/// use bevy_aseprite_ultra::prelude::*;
///
/// fn load_player(server: Res<AssetServer>) -> Handle<Aseprite> {
///     server
///         .load_builder()
///         .with_settings::<AsepriteLoaderSettings>(|settings| {
///             settings.layer_selection = LayerSelectionSetting::Mask(vec!["body".into()]);
///         })
///         .load("player.aseprite")
/// }
/// ```
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub enum LayerSelectionSetting {
    /// Render all layers, including layers hidden in the aseprite file.
    All,
    /// Render layers marked visible in the aseprite file.
    #[default]
    Visible,
    /// Render only layers with a matching name, visible or not.
    Mask(Vec<String>),
}

#[derive(Serialize, Deserialize, Debug)]
pub struct AsepriteLoaderSettings {
    pub sampler: ImageSampler,
    /// Which layers to render into the atlas.
    #[serde(default)]
    pub layer_selection: LayerSelectionSetting,
    #[serde(skip)]
    pub variant_layers: Option<Vec<String>>,
}

impl Default for AsepriteLoaderSettings {
    fn default() -> Self {
        Self {
            sampler: ImageSampler::nearest(),
            layer_selection: LayerSelectionSetting::Visible,
            variant_layers: None,
        }
    }
}

pub trait LoadAsepriteLayers {
    fn load_aseprite_layers<'a>(
        &self,
        path: impl Into<AssetPath<'a>>,
        layers: impl IntoIterator<Item = impl Into<String>>,
    ) -> Handle<Aseprite>;
}

impl LoadAsepriteLayers for AssetServer {
    fn load_aseprite_layers<'a>(
        &self,
        path: impl Into<AssetPath<'a>>,
        layers: impl IntoIterator<Item = impl Into<String>>,
    ) -> Handle<Aseprite> {
        let mut layers = layers.into_iter().map(Into::into).collect::<Vec<String>>();
        layers.sort_unstable();
        layers.dedup();
        let path = path.into().into_owned().with_label(variant_label(&layers));

        self.load_builder()
            .with_settings::<AsepriteLoaderSettings>(move |settings| {
                settings.variant_layers = Some(layers.clone());
            })
            .load(path)
    }
}

fn variant_label(sorted_layers: &[String]) -> String {
    format!("layers{sorted_layers:?}")
}

impl AssetLoader for AsepriteLoader {
    type Asset = Aseprite;
    type Settings = AsepriteLoaderSettings;
    type Error = super::error::AsepriteError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        settings: &Self::Settings,
        load_context: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| AsepriteError::ReadError)?;

        let raw = AsepriteFile::load(&bytes)?;

        let variants = match &settings.variant_layers {
            Some(layers) => {
                self.remember_variant(load_context.path(), layers);
                vec![layers.clone()]
            }
            None => self.variants_in_use(load_context),
        };

        for layers in variants {
            let label = variant_label(&layers);
            let variant = Self::build_aseprite(
                &raw,
                &LayerSelectionSetting::Mask(layers),
                &settings.sampler,
                load_context,
                format!("{label}/atlas_layout"),
                format!("{label}/atlas_texture"),
            )?;
            load_context.add_labeled_asset(label, variant);
        }

        Self::build_aseprite(
            &raw,
            &settings.layer_selection,
            &settings.sampler,
            load_context,
            "atlas_layout".into(),
            "atlas_texture".into(),
        )
    }

    fn extensions(&self) -> &[&str] {
        &["aseprite", "ase"]
    }
}

impl AsepriteLoader {
    fn remember_variant(&self, path: &AssetPath<'static>, layers: &[String]) {
        self.requested_variants
            .lock()
            .unwrap()
            .entry(path.clone())
            .or_default()
            .insert(layers.to_vec());
    }

    fn variants_in_use(&self, load_context: &LoadContext<'_>) -> Vec<Vec<String>> {
        let mut requested_variants = self.requested_variants.lock().unwrap();
        let Some(variants) = requested_variants.get_mut(load_context.path()) else {
            return Vec::new();
        };
        variants.retain(|layers| load_context.has_labeled_asset(variant_label(layers)));
        variants.iter().cloned().collect()
    }

    fn build_aseprite(
        raw: &AsepriteFile,
        layer_selection: &LayerSelectionSetting,
        sampler: &ImageSampler,
        load_context: &mut LoadContext<'_>,
        layout_label: String,
        texture_label: String,
    ) -> Result<Aseprite, AsepriteError> {
        let layer_selection = match layer_selection {
            LayerSelectionSetting::All => LayerSelection::All,
            LayerSelectionSetting::Visible => LayerSelection::Visible,
            LayerSelectionSetting::Mask(names) => {
                for name in names.iter() {
                    if !raw.layers().iter().any(|layer| &layer.name == name) {
                        warn!("layer selection mask contains an unknown layer: {name}");
                    }
                }
                let names = names.iter().map(String::as_str).collect::<Vec<_>>();
                raw.select_layers_by_name(&names)
            }
        };

        let mut frame_images = Vec::new();
        let mut atlas_builder = TextureAtlasBuilder::default();
        atlas_builder.max_size(UVec2::splat(4096));
        atlas_builder.padding(UVec2::splat(2));

        let mut images = Vec::new();

        for (index, _frame) in raw.frames().iter().enumerate() {
            let (width, height) = raw.size();
            let mut buffer = vec![0; width as usize * height as usize * 4];

            raw.render_frame(index, buffer.as_mut_slice(), &layer_selection)?;

            let image = Image {
                sampler: sampler.clone(),
                ..Image::new(
                    Extent3d {
                        width: width as u32,
                        height: height as u32,
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    buffer.clone(),
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::default(),
                )
            };
            images.push(image);
        }

        for image in images.iter() {
            let handle_id = AssetId::Uuid {
                uuid: Uuid::new_v4(),
            };

            frame_images.push(handle_id);
            atlas_builder.add_texture(Some(handle_id), image);
        }

        // ----------------------------- atlas
        let (mut layout, source, image) = atlas_builder.build()?;

        let frame_indicies = frame_images
            .iter()
            .map(|id| source.texture_ids.get(id).cloned().unwrap())
            .collect::<Vec<_>>();

        // ----------------------------- slices
        let mut slices = HashMap::new();
        raw.slices().iter().for_each(|slice| {
            let slice_key = slice.slice_keys.first().unwrap();

            let min = Vec2::new(slice_key.x as f32, slice_key.y as f32);
            let max = min + Vec2::new(slice_key.width as f32, slice_key.height as f32);

            let pivot = slice_key
                .pivot
                .map(|pivot| Vec2::new(pivot.x as f32, pivot.y as f32));

            let nine_patch = slice_key.nine_patch.map(|nine_patch| {
                Vec4::new(
                    nine_patch.x as f32,
                    nine_patch.y as f32,
                    nine_patch.width as f32,
                    nine_patch.height as f32,
                )
            });

            let layout_id = layout.add_texture(URect::from_corners(min.as_uvec2(), max.as_uvec2()));

            let mut keys = Vec::new();
            for key in &slice.slice_keys {
                let k_min = Vec2::new(key.x as f32, key.y as f32);
                let k_max = k_min + Vec2::new(key.width as f32, key.height as f32);

                let k_pivot = key.pivot.map(|p| Vec2::new(p.x as f32, p.y as f32));

                let k_nine_patch = key.nine_patch.map(|np| {
                    Vec4::new(np.x as f32, np.y as f32, np.width as f32, np.height as f32)
                });

                keys.push(SliceKeyMeta {
                    frame: key.frame_number as usize,
                    rect: Rect::from_corners(k_min, k_max),
                    pivot: k_pivot,
                    nine_patch: k_nine_patch,
                });
            }

            slices.insert(
                slice.name.into(),
                SliceMeta {
                    rect: Rect::from_corners(min, max),
                    atlas_id: layout_id,
                    pivot,
                    nine_patch,
                    keys,
                },
            );
        });

        let atlas_layout = load_context.add_labeled_asset(layout_label, layout);
        let atlas_image = load_context.add_labeled_asset(texture_label, image);

        // ---------------------------- tags
        let mut tags = HashMap::new();
        raw.tags().iter().for_each(|tag| {
            tags.insert(
                tag.name.clone(),
                TagMeta {
                    direction: tag.direction,
                    range: tag.range.clone(),
                    repeat: tag.repeat.unwrap_or(0),
                },
            );
        });

        // ---------------------------- frames
        let frame_durations = raw
            .frames()
            .iter()
            .map(|frame| std::time::Duration::from_millis(u64::from(frame.duration)))
            .collect();

        Ok(Aseprite {
            slices,
            tags,
            frame_durations,
            atlas_layout,
            atlas_image,
            frame_indicies,
        })
    }
}
