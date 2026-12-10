use std::borrow::Cow;
use std::io::Read;

use serde_json::{Value, json};

use super::{RenderError, canonical, hash};

pub(super) const NODE_VERSION: &str = "24.22.1";
pub(super) const MAX_BUNDLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Family {
    Ranking,
    Matrix,
    Categorical,
    Points,
    Advanced,
}

impl Family {
    pub(super) const ALL: [Self; 5] = [
        Self::Ranking,
        Self::Matrix,
        Self::Categorical,
        Self::Points,
        Self::Advanced,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Ranking => "ranking",
            Self::Matrix => "matrix",
            Self::Categorical => "categorical",
            Self::Points => "points",
            Self::Advanced => "advanced",
        }
    }

    pub(super) fn profile(self) -> String {
        format!("{}-svg-ja-jp-node24-echarts6.v1", self.name())
    }
}

type Pin = (&'static [u8], &'static str);

const FAMILIES: [[Pin; 3]; 5] = [
    [
        (
            include_bytes!("../../../../resources/renderer/bootstrap.js"),
            "9d0bd0a364c5c96c6224913ced51c1eb316774b0387c29de3fa8adc5f86b76aa",
        ),
        (
            include_bytes!("../../../../resources/renderer/renderer-build-manifest.json"),
            "682d16ff286965ff24732d2df19da93886cd8e1c2be3c1f1abdb59d131560f18",
        ),
        (
            include_bytes!("../../../../resources/renderer/renderer.bundle.js"),
            "f90a25664ce4ba931ddc04e43cfbc2f1c53360a379a3f03f279d44eb89c9a6f6",
        ),
    ],
    [
        (
            include_bytes!("../../../../resources/renderer/matrix-bootstrap.js"),
            "448d8250d45bb473b51b669310f37c147fe39e29d0a777daea12d34b6c093999",
        ),
        (
            include_bytes!("../../../../resources/renderer/matrix-renderer-build-manifest.json"),
            "29add2352602c6676c2980075f87b720f3dd7390e5856713e75c194d60ca1c90",
        ),
        (
            include_bytes!("../../../../resources/renderer/matrix-renderer.bundle.js"),
            "24cd8cfbfff86e926c08730037fb2e2eba15894027755efeac32a415adaba547",
        ),
    ],
    [
        (
            include_bytes!("../../../../resources/renderer/categorical-bootstrap.js"),
            "933a0e1d6907111ee5962650846c5b8a37054856a7bf5134f198ca43be1a7c59",
        ),
        (
            include_bytes!(
                "../../../../resources/renderer/categorical-renderer-build-manifest.json"
            ),
            "a3ac05b8e1fa531a46eef6eb5213acf9f302b1b76eb989a02a6b2bc500bf1a97",
        ),
        (
            include_bytes!("../../../../resources/renderer/categorical-renderer.bundle.js"),
            "433b4f894097bb616d12d25e8913b43b4aaa693b9de57e7bbfcdf9363ae40526",
        ),
    ],
    [
        (
            include_bytes!("../../../../resources/renderer/points-bootstrap.js"),
            "69b86dbf693a2fbbd943fb3503a5698da4299248e1d939887176478adf26262e",
        ),
        (
            include_bytes!("../../../../resources/renderer/points-renderer-build-manifest.json"),
            "ab8a4aa1c5945084fc370441998fc7c4747eaf089052abb855ce38a7c41f69a8",
        ),
        (
            include_bytes!("../../../../resources/renderer/points-renderer.bundle.js"),
            "2798df1e7feb5686b270d92772fb82e44fb375fc68f7ecf5a0074b8b465b6793",
        ),
    ],
    [
        (
            include_bytes!("../../../../resources/renderer/advanced-bootstrap.js"),
            "7fb93d54145928904738b4c2e839158bc847fae4ee6d90c37820d4813a57e78a",
        ),
        (
            include_bytes!("../../../../resources/renderer/advanced-renderer-build-manifest.json"),
            "5d3c6e0e070371208896be2edd666bc2421d9ee96b81565bae7f3e7367809438",
        ),
        (
            include_bytes!("../../../../resources/renderer/advanced-renderer.bundle.js.gz"),
            "7c01ad8249b0fe84575b0f47863339c0559857ca2e993aefbcea0725d444d14c",
        ),
    ],
];

const SCHEMAS: [Pin; 9] = [
    (
        include_bytes!("../../../../resources/schemas/renderer-build-manifest.schema.json"),
        "c9c0cf2581b5467fe5941672093ab26ebacf9f5d33d4c218c9ee0e61077f8b2b",
    ),
    (
        include_bytes!("../../../../resources/schemas/renderer-request.schema.json"),
        "cefcb2c0e7bfb295d99b9a284078917e2aa7234fd881ba725b69eef19a8ba0cd",
    ),
    (
        include_bytes!("../../../../resources/schemas/renderer-response.schema.json"),
        "968a0ff43a1b5e84532cb2589c46cac8eea17a3f61ceadabba84d7c6d28e077e",
    ),
    (
        include_bytes!("../../../../resources/schemas/matrix-renderer-response.schema.json"),
        "7a16f681421fda129f62ae17f224a960352b499f994104716385d701c595452b",
    ),
    (
        include_bytes!("../../../../resources/schemas/categorical-renderer-response.schema.json"),
        "77643677416f756f2f97ed8bb9cfe2e27b233d2f5baa76abaf310415a913954b",
    ),
    (
        include_bytes!("../../../../resources/schemas/points-renderer-response.schema.json"),
        "4d766ce0cbef4e568a112ff1c184a064b37df8db712f60300089f768b019e812",
    ),
    (
        include_bytes!("../../../../resources/schemas/advanced-chart-model-v1.schema.json"),
        "291478994d148cf34652c13f72514dbb2cdc53fb669cb427c690e728b36532c8",
    ),
    (
        include_bytes!("../../../../resources/schemas/advanced-render-spec-v1.schema.json"),
        "57bf0da78ebebdb7b97b0c62698884e3cd87c6cd125fb84f0745db648be8cca8",
    ),
    (
        include_bytes!("../../../../resources/schemas/advanced-renderer-response.schema.json"),
        "e1fcc68329a9deb02b220fa472edf32acc1521e428e3b5030977a9126270bc18",
    ),
];

const ADVANCED_BUNDLE_HASH: &str =
    "98d5971fced4e1e55634e4ee8bbe9ccf2168c22275494c75855220761a588d1a";

pub(super) struct Resources {
    pub bootstrap: &'static str,
    pub bundle: Cow<'static, [u8]>,
    pub build_digest: String,
    pub runtime: Value,
}

fn decode_bundle(raw: &[u8]) -> Result<Vec<u8>, RenderError> {
    let mut decoder = flate2::bufread::GzDecoder::new(raw);
    let mut output = Vec::new();
    (&mut decoder)
        .take((MAX_BUNDLE_BYTES + 1) as u64)
        .read_to_end(&mut output)
        .map_err(|_| RenderError::Unavailable)?;
    if output.len() > MAX_BUNDLE_BYTES || !decoder.into_inner().is_empty() {
        return Err(RenderError::Unavailable);
    }
    Ok(output)
}

pub(super) fn verified(family: Family) -> Result<Resources, RenderError> {
    let pins = FAMILIES[family as usize];
    if pins
        .iter()
        .chain(&SCHEMAS)
        .any(|(bytes, pin)| hash(bytes) != *pin)
    {
        return Err(RenderError::Unavailable);
    }
    let [
        (bootstrap, bootstrap_pin),
        (manifest, _),
        (bundle, bundle_pin),
    ] = pins;
    let (bundle, decoded_pin) = if family == Family::Advanced {
        (Cow::Owned(decode_bundle(bundle)?), ADVANCED_BUNDLE_HASH)
    } else {
        (Cow::Borrowed(bundle), bundle_pin)
    };
    let manifest: Value = serde_json::from_slice(manifest).map_err(|_| RenderError::Unavailable)?;
    let expected = json!({
        "bootstrap_sha256": bootstrap_pin,
        "build_tool_id": "patent-analysis.renderer-bundler",
        "build_tool_version": "1.0.0",
        "echarts_version": "6.1.0",
        "renderer_build_manifest_version": "1.0.0",
        "renderer_bundle_sha256": decoded_pin,
        "renderer_protocol_version": "1.0.0",
    });
    if manifest != expected || hash(&bundle) != decoded_pin {
        return Err(RenderError::Unavailable);
    }
    let build_digest = hash(&canonical(&manifest));
    let runtime = json!({
        "node_version": NODE_VERSION,
        "echarts_version": "6.1.0",
        "renderer_build_digest": build_digest,
        "render_profile_id": family.profile(),
    });
    let bootstrap = std::str::from_utf8(bootstrap).map_err(|_| RenderError::Unavailable)?;
    Ok(Resources {
        bootstrap,
        bundle,
        build_digest,
        runtime,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_match_and_gzip_has_one_member() {
        for family in Family::ALL {
            verified(family).unwrap();
        }
        let archive = FAMILIES[Family::Advanced as usize][2].0;
        let trailing = [archive, &[0]].concat();
        assert!(decode_bundle(&trailing).is_err());
        assert!(decode_bundle(&archive[..archive.len() - 1]).is_err());
    }
}
