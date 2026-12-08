use bevy::gltf::GltfMaterialExtras;
use bevy::prelude::*;

/// Bevy 0.20 squares its material reflectance, including its color tint.
/// Restore the linear F0 exported with KHR_materials_specular on our car paints.
pub(crate) fn bind(
    draws: Query<
        (&GltfMaterialExtras, &MeshMaterial3d<StandardMaterial>),
        Added<MeshMaterial3d<StandardMaterial>>,
    >,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (extras, handle) in &draws {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&extras.value) else {
            continue;
        };
        let Some(f0) = value
            .get("paintF0")
            .and_then(|v| serde_json::from_value::<[f32; 3]>(v.clone()).ok())
        else {
            continue;
        };
        let [r, g, b] = f0.map(|v| (v / 0.04).sqrt());
        let tint = Color::linear_rgb(r, g, b);
        if let Some(mut material) = materials.get_mut(&handle.0) {
            material.specular_tint = tint;
        }
    }
}
