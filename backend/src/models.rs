//! Registro único de modelos — port de `backend/models.ts`.
//!
//! Cada entrada reusa o mesmo fluxo do proxy: mesma página, mesmo TAP de
//! captura, mesmo SSE e mesmas retentativas.

/// Página do Playground que resolve o captcha e monta a requisição.
#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub page: &'static str,
    /// Declaração explícita de suporte nativo a visão.
    pub supports_vision: Option<bool>,
}

pub const ADAPTERS: &[(&str, Adapter)] = &[
    (
        "moonshotai/kimi-k3.1-pro",
        Adapter { page: "https://build.nvidia.com/moonshotai/kimi-k3_1-pro/playground", supports_vision: None },
    ),
    (
        "minimaxai/minimax-m3.1-flash",
        Adapter {
            page: "https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground",
            supports_vision: Some(true),
        },
    ),
    (
        "z-ai/glm-5.3-flash",
        Adapter { page: "https://build.nvidia.com/z-ai/glm-5-3-flash/playground", supports_vision: None },
    ),
    (
        "thinkingmachines/inkling-2-mini",
        Adapter { page: "https://build.nvidia.com/thinkingmachines/inkling-2-mini/playground", supports_vision: None },
    ),
];

impl serde::Serialize for ModelId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for ModelId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        ModelId::from_id(&s).ok_or_else(|| serde::de::Error::custom(format!("modelo desconhecido: {s}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelId {
    Kimi,
    Minimax,
    Glm,
    Inkling,
}

impl ModelId {
    pub fn all() -> [ModelId; 4] {
        [ModelId::Kimi, ModelId::Minimax, ModelId::Glm, ModelId::Inkling]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelId::Kimi => "moonshotai/kimi-k3.1-pro",
            ModelId::Minimax => "minimaxai/minimax-m3.1-flash",
            ModelId::Glm => "z-ai/glm-5.3-flash",
            ModelId::Inkling => "thinkingmachines/inkling-2-mini",
        }
    }
    pub fn from_id(id: &str) -> Option<ModelId> {
        ModelId::all().into_iter().find(|m| m.as_str() == id)
    }
    /// Aceita também ids já tipados como visão (nemotron omni tem página).
    pub fn page(&self) -> &'static str {
        adapter(self.as_str()).unwrap().page
    }
}

pub fn adapter(model: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().find(|(id, _)| *id == model).map(|(_, a)| a)
}

pub fn all_models() -> Vec<&'static str> {
    ADAPTERS.iter().map(|(id, _)| *id).collect()
}

pub const DEFAULT_MODEL: ModelId = ModelId::Kimi;

pub fn default_model() -> &'static str {
    DEFAULT_MODEL.as_str()
}

pub const ORCHESTRATOR_MODEL: &str = "orchestrator";

pub fn is_orchestrator_model(value: &str) -> bool {
    value == ORCHESTRATOR_MODEL
}

fn canonical_adapter_id(value: &str) -> Option<&'static str> {
    let table: &'static [(&str, Adapter)] = ADAPTERS;
    table.iter().find(|(id, _)| *id == value).map(|(id, _)| *id)
}

pub fn select_model(value: Option<&str>) -> Result<&'static str, String> {
    let value = value.unwrap_or(default_model());
    if let Some(id) = canonical_adapter_id(value) {
        return Ok(id);
    }
    Err(format!("Modelo inválido. Escolha {}.", all_models().join(" ou ")))
}

pub fn select_requested_model(value: Option<&str>) -> Result<&'static str, String> {
    let value = value.unwrap_or(default_model());
    if is_orchestrator_model(value) {
        return Ok(ORCHESTRATOR_MODEL);
    }
    if let Some(id) = canonical_adapter_id(value) {
        return Ok(id);
    }
    let mut choices = all_models();
    choices.push(ORCHESTRATOR_MODEL);
    Err(format!("Modelo inválido. Escolha {}.", choices.join(" ou ")))
}

pub fn resolve_supports_vision(model: &str, metadata_supports_vision: Option<bool>) -> Option<bool> {
    if let Some(a) = adapter(model) {
        if let Some(v) = a.supports_vision {
            return Some(v);
        }
    }
    metadata_supports_vision
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisionAdapter {
    pub label: &'static str,
    pub transport: &'static str,
    pub endpoint: &'static str,
    pub max_base64_chars: Option<usize>,
    pub page: Option<&'static str>,
}

pub const VISION_ADAPTERS: &[(&str, VisionAdapter)] = &[
    (
        "google/paligemma",
        VisionAdapter {
            label: "Google PaliGemma",
            transport: "nvidia-api",
            endpoint: "https://ai.api.nvidia.com/v1/vlm/google/paligemma",
            max_base64_chars: Some(180_000),
            page: None,
        },
    ),
    (
        "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
        VisionAdapter {
            label: "NVIDIA Nemotron 3 Nano Omni 30B",
            transport: "both",
            endpoint: "https://integrate.api.nvidia.com/v1/chat/completions",
            max_base64_chars: None,
            page: Some(
                "https://build.nvidia.com/nvidia/nemotron-3-nano-omni-30b-a3b-reasoning/playground",
            ),
        },
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisionModelId {
    PaliGemma,
    NemotronOmni,
}

impl VisionModelId {
    pub fn all() -> [VisionModelId; 2] {
        [VisionModelId::PaliGemma, VisionModelId::NemotronOmni]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            VisionModelId::PaliGemma => "google/paligemma",
            VisionModelId::NemotronOmni => "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
        }
    }
    pub fn from_id(id: &str) -> Option<VisionModelId> {
        [VisionModelId::PaliGemma, VisionModelId::NemotronOmni]
            .into_iter()
            .find(|m| m.as_str() == id)
    }
    pub fn adapter(&self) -> &'static VisionAdapter {
        &VISION_ADAPTERS.iter().find(|(id, _)| *id == self.as_str()).unwrap().1
    }
}

pub fn vision_adapter(model: &str) -> Option<&'static VisionAdapter> {
    VISION_ADAPTERS.iter().find(|(id, _)| *id == model).map(|(_, a)| a)
}

pub fn all_vision_models() -> Vec<&'static str> {
    VISION_ADAPTERS.iter().map(|(id, _)| *id).collect()
}

pub fn is_vision_model_id(value: &str) -> bool {
    vision_adapter(value).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyModel {
    Playground(ModelId),
    Vision(VisionModelId),
}

impl AnyModel {
    pub fn as_str(&self) -> &'static str {
        match self {
            AnyModel::Playground(m) => m.as_str(),
            AnyModel::Vision(m) => m.as_str(),
        }
    }
    pub fn from_id(id: &str) -> Option<AnyModel> {
        ModelId::from_id(id)
            .map(AnyModel::Playground)
            .or_else(|| VisionModelId::from_id(id).map(AnyModel::Vision))
    }
    pub fn is_vision(&self) -> bool {
        matches!(self, AnyModel::Vision(_))
    }
}

pub fn playground_page_for_model(model: &str) -> Option<&'static str> {
    if let Some(a) = adapter(model) {
        return Some(a.page);
    }
    if model == "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning" {
        return vision_adapter(model).and_then(|a| a.page);
    }
    None
}
