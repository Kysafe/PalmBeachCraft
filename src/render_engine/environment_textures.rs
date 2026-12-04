//! Linear HDR sky and linear normal data; neither texture uses sRGB decoding.
use bevy::{
    asset::RenderAssetUsages,
    image::{
        CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler,
        ImageSamplerDescriptor, ImageType,
    },
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

pub fn load_starmap(
    images: &mut Assets<Image>,
    supported_formats: CompressedImageFormats,
) -> Handle<Image> {
    if supported_formats.contains(CompressedImageFormats::BC) {
        let relative = std::path::Path::new("assets/textures/environment")
            .join("starmap_2020_4k_bc6h.dds");
        let path = if relative.is_file() {
            relative
        } else {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
        };
        let decoded = std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                Image::from_buffer(
                    &bytes,
                    ImageType::Extension("dds"),
                    supported_formats,
                    false,
                    ImageSampler::Default,
                    RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
                )
                .map_err(|error| error.to_string())
            });
        match decoded {
            Ok(mut image) => {
                image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::Repeat,
                    address_mode_v: ImageAddressMode::ClampToEdge,
                    mag_filter: ImageFilterMode::Linear,
                    min_filter: ImageFilterMode::Linear,
                    ..default()
                });
                info!(
                    "Environment texture starmap_2020_4k_bc6h.dds: {}x{} (BC6H)",
                    image.texture_descriptor.size.width,
                    image.texture_descriptor.size.height
                );
                return images.add(image);
            }
            Err(error) => warn!(
                "Could not load BC6H starmap {}: {error}; falling back to EXR",
                path.display()
            ),
        }
    } else {
        info!("GPU does not support BC texture compression; loading the EXR starmap");
    }

    load(images, "starmap_2020_4k.exr", true)
}

pub fn load(images: &mut Assets<Image>, name: &str, hdr: bool) -> Handle<Image> {
    let relative = std::path::Path::new("assets/textures/environment").join(name);
    let path = if relative.is_file() {
        relative
    } else {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
    };
    let decoded = image::open(&path);
    let (width, height, data, format) = match decoded {
        Ok(image) if hdr => {
            let image = image.to_rgba32f();
            let data = image
                .as_raw()
                .iter()
                .flat_map(|v| {
                    let v = if v.is_finite() {
                        v.clamp(0.0, 65504.0)
                    } else {
                        0.0
                    };
                    half::f16::from_f32(v).to_le_bytes()
                })
                .collect();
            (
                image.width(),
                image.height(),
                data,
                TextureFormat::Rgba16Float,
            )
        }
        Ok(image) => {
            let image = image.to_rgba8();
            (
                image.width(),
                image.height(),
                image.into_raw(),
                TextureFormat::Rgba8Unorm,
            )
        }
        Err(error) => {
            warn!("Environment texture {}: {error}", path.display());
            (
                1,
                1,
                if hdr {
                    vec![0, 0, 0, 255]
                } else {
                    vec![128, 128, 255, 255]
                },
                TextureFormat::Rgba8Unorm,
            )
        }
    };
    info!("Environment texture {name}: {width}x{height}");
    let mut image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        format,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    if !hdr {
        let mut mip = image::RgbaImage::from_raw(
            width,
            height,
            image.data.as_ref().unwrap().clone(),
        )
        .expect("environment normal texture contains RGBA8 pixels");
        while mip.width() > 1 || mip.height() > 1 {
            mip = image::imageops::resize(
                &mip,
                (mip.width() / 2).max(1),
                (mip.height() / 2).max(1),
                image::imageops::FilterType::Triangle,
            );
            image.data.as_mut().unwrap().extend_from_slice(mip.as_raw());
            image.texture_descriptor.mip_level_count += 1;
        }
    }
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: if hdr {
            ImageAddressMode::ClampToEdge
        } else {
            ImageAddressMode::Repeat
        },
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..default()
    });
    images.add(image)
}
