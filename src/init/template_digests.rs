//! Content fingerprints for generated rule documents across template releases.

/// One release-specific digest for a generated rule document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TemplateDigest {
    pub(super) release: &'static str,
    pub(super) path: &'static str,
    pub(super) sha256: &'static str,
}

/// Digests for v0.5.0/v0.6.0 rules and prior Codex documents: v0.11.1 (pre-mobile)
/// and the document shipped unchanged from v0.12.0 through v0.15.1
/// (pre-state-and-concurrency).
pub(super) const LEGACY_TEMPLATE_DIGESTS: &[TemplateDigest] = &[
    TemplateDigest {
        release: "v0.11.1",
        path: "AGENTS.md",
        sha256: "0688a63bf06089e5bacf458ab5ebf1dbf846ae64efc264bf72959980b82caea6",
    },
    TemplateDigest {
        release: "v0.12.0-v0.15.1",
        path: "AGENTS.md",
        sha256: "26b46d1976dbe90bf979878cf82650797f46e7bcb2df7887fa896e29d18b4909",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "standards.md",
        sha256: "95808e980e62717bf7375c14a788ccd997ba4e9acaa21732c8dc5eca27b6c374",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "c-cpp.md",
        sha256: "c97be46d9f6be83c016971835b36624a5910f73c459d4c235558c69a8c08c657",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "config.md",
        sha256: "c5b85c812f67ae840e5180fe17b6d4d5345def16fe9b5f8b20fec60826463528",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "csharp.md",
        sha256: "83f3216367c47adea22320bb4d7a7573307705d8f04be5f99c8748c0a82273c3",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "go.md",
        sha256: "ab3d95bbdc89dbb157c9c4763e1656ba306e88a5ddb9312803e7c16cafffe03a",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "infrastructure.md",
        sha256: "4c4052c8dd07f7374952546b3c7cf09dd8db461d8ef9ba3deb44766f35ee6fdf",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "jvm.md",
        sha256: "e2dc81e257fbbd9d5398983e99cf6a7141b64806de179e20a12f7ac921aff262",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/core.md",
        sha256: "9e683b33d4a4a9b4e7a18ca22120f0251efb6b8d1bf374f946ac27574d93d8fd",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/go.md",
        sha256: "f258264299dff9aa091c05efe47eff9e1acb362854569e833bfb61a352564e3a",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/python.md",
        sha256: "f0739e242ea8f20624373680235e452f43fe6b1860eeb44116b0bf95ea1d9502",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/react.md",
        sha256: "772711408f2122eafb5bb82e9e16d915e17506b7d9d920afb1e6009f4b0d0ad7",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/rust.md",
        sha256: "ad4c0869d1bc9f13a49c65d8b9362fa64cd729703c20aedcff09624b5d2b5b4f",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/sql.md",
        sha256: "a7a92c7b1a85c84364a3b787011abf4af8da0333fd17db1450995e80e7ab3aa5",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/testing.md",
        sha256: "0b366a2455c01188bb17c69067dce8a22dbc5273eca504c1047869b30fcce6ce",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "patterns/typescript.md",
        sha256: "e46557daa4ae235affbbdcb5d7a136433d98f1cc9cbba2909e5964b11eef62fd",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "python.md",
        sha256: "a80c2e77e1cd760385004bacf65fcc1fd044ada2c59033035604168fcfc01e32",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "react.md",
        sha256: "11f306003ff7201f9ce611528de4de3e87e0aa530227094a9254356a7240573e",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "rust.md",
        sha256: "78daa0590f22a7007017e6fb7b31d89d50c30ecf3813fa60d9fa24ee72a4e6c5",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "shell.md",
        sha256: "3c77bf73bb5d4890d8e84d7001bdd45ba3ea75b999238e3c86f2389e20409078",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "sql.md",
        sha256: "ca2b09ec6dadd89124ca08e59d27d98aed60979449c387d6d09a725edbd07e4f",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "testing.md",
        sha256: "5c4b17ce8e22a5ce1f8b526ca0cefeeee133a8a536b73c69fe6732ebcf17ba8b",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "typescript.md",
        sha256: "48b040c6b9e590dfecb7d4b9c1b929b148740e95bbff583774d21dc0058e2ce9",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "web-ui.md",
        sha256: "728cb6c2c8653e1d2c922c9aaede03502996c650394069355ff5288dc9149c79",
    },
    TemplateDigest {
        release: "v0.5.0",
        path: "AGENTS.md",
        sha256: "42a14d9fa7763677aac1ff3a5852d8009688711772213e98a5cf9125498c6f18",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "standards.md",
        sha256: "95808e980e62717bf7375c14a788ccd997ba4e9acaa21732c8dc5eca27b6c374",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "c-cpp.md",
        sha256: "c97be46d9f6be83c016971835b36624a5910f73c459d4c235558c69a8c08c657",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "config.md",
        sha256: "c5b85c812f67ae840e5180fe17b6d4d5345def16fe9b5f8b20fec60826463528",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "csharp.md",
        sha256: "83f3216367c47adea22320bb4d7a7573307705d8f04be5f99c8748c0a82273c3",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "go.md",
        sha256: "ab3d95bbdc89dbb157c9c4763e1656ba306e88a5ddb9312803e7c16cafffe03a",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "infrastructure.md",
        sha256: "4c4052c8dd07f7374952546b3c7cf09dd8db461d8ef9ba3deb44766f35ee6fdf",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "jvm.md",
        sha256: "e2dc81e257fbbd9d5398983e99cf6a7141b64806de179e20a12f7ac921aff262",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/core.md",
        sha256: "9e683b33d4a4a9b4e7a18ca22120f0251efb6b8d1bf374f946ac27574d93d8fd",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/go.md",
        sha256: "f258264299dff9aa091c05efe47eff9e1acb362854569e833bfb61a352564e3a",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/python.md",
        sha256: "f0739e242ea8f20624373680235e452f43fe6b1860eeb44116b0bf95ea1d9502",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/react.md",
        sha256: "772711408f2122eafb5bb82e9e16d915e17506b7d9d920afb1e6009f4b0d0ad7",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/rust.md",
        sha256: "ad4c0869d1bc9f13a49c65d8b9362fa64cd729703c20aedcff09624b5d2b5b4f",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/sql.md",
        sha256: "a7a92c7b1a85c84364a3b787011abf4af8da0333fd17db1450995e80e7ab3aa5",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/testing.md",
        sha256: "0b366a2455c01188bb17c69067dce8a22dbc5273eca504c1047869b30fcce6ce",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "patterns/typescript.md",
        sha256: "e46557daa4ae235affbbdcb5d7a136433d98f1cc9cbba2909e5964b11eef62fd",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "python.md",
        sha256: "a80c2e77e1cd760385004bacf65fcc1fd044ada2c59033035604168fcfc01e32",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "react.md",
        sha256: "11f306003ff7201f9ce611528de4de3e87e0aa530227094a9254356a7240573e",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "rust.md",
        sha256: "78daa0590f22a7007017e6fb7b31d89d50c30ecf3813fa60d9fa24ee72a4e6c5",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "shell.md",
        sha256: "3c77bf73bb5d4890d8e84d7001bdd45ba3ea75b999238e3c86f2389e20409078",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "sql.md",
        sha256: "ca2b09ec6dadd89124ca08e59d27d98aed60979449c387d6d09a725edbd07e4f",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "testing.md",
        sha256: "5c4b17ce8e22a5ce1f8b526ca0cefeeee133a8a536b73c69fe6732ebcf17ba8b",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "typescript.md",
        sha256: "48b040c6b9e590dfecb7d4b9c1b929b148740e95bbff583774d21dc0058e2ce9",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "web-ui.md",
        sha256: "728cb6c2c8653e1d2c922c9aaede03502996c650394069355ff5288dc9149c79",
    },
    TemplateDigest {
        release: "v0.6.0",
        path: "AGENTS.md",
        sha256: "42a14d9fa7763677aac1ff3a5852d8009688711772213e98a5cf9125498c6f18",
    },
];

/// Digests for the currently embedded templates, used to keep this ledger in sync.
#[cfg(test)]
pub(super) const CURRENT_TEMPLATE_DIGESTS: &[TemplateDigest] = &[
    TemplateDigest {
        release: "current",
        path: "mobile-ui.md",
        sha256: "8d4f780ee12a0f095c36c1c147099dcf967e6adb0de6ca57f560b90bdbb5fb17",
    },
    TemplateDigest {
        release: "current",
        path: "ios-ui.md",
        sha256: "bc94e583b475790376cad0b2bbcc4419d3d1eb671b75be98111d336cb1b48aeb",
    },
    TemplateDigest {
        release: "current",
        path: "android-ui.md",
        sha256: "62f552172787ac257fbd1c1cd8d0c602eac0c2a9b3f63b8e9c9dd74f3134f83e",
    },
    TemplateDigest {
        release: "current",
        path: "standards.md",
        sha256: "bd08bb0fddfbcd0d6fe625837a1beee972f00e8a5e23a985488485e6e038bab5",
    },
    TemplateDigest {
        release: "current",
        path: "c-cpp.md",
        sha256: "bfed4f770e5e56dca1464f1ddb31903392eda482a40df5ff345322a03f0c682d",
    },
    TemplateDigest {
        release: "current",
        path: "anti-slop.md",
        sha256: "155755c064c9d3e57a59f277f994b35cc08307735d9b23babaa47a3143397ea2",
    },
    TemplateDigest {
        release: "current",
        path: "code-organization.md",
        sha256: "69a61556d974d4a620cd2725f80b8262940001320740d8cb7d84da1af72c4009",
    },
    TemplateDigest {
        release: "current",
        path: "config.md",
        sha256: "af8a95cd6a45c0949351d96222496bb980cfa85ccab2e8088b295aa673a149f3",
    },
    TemplateDigest {
        release: "current",
        path: "csharp.md",
        sha256: "a5c176270833b17a2c263a1058ccfb1af7cba2dc146ea26bfeb4e905e2b3c56d",
    },
    TemplateDigest {
        release: "current",
        path: "error-handling.md",
        sha256: "8b6fa0c3d0167bce6325fac7d6eea8d2136a50c92094972884e52efc4fa82cc0",
    },
    TemplateDigest {
        release: "current",
        path: "go.md",
        sha256: "2e1296884c6a4c95bbe5536b8a353fb54bbf935d6d20f67581eeaee9458e12ff",
    },
    TemplateDigest {
        release: "current",
        path: "infrastructure.md",
        sha256: "722deb2fff710e20c71de83d263fa2c80a453760751949c336234efc57ccab92",
    },
    TemplateDigest {
        release: "current",
        path: "jvm.md",
        sha256: "e433460464d2ac8ccf4af779b2760d4826bc83798fa1b7c4888f6bcf5d34ec4e",
    },
    TemplateDigest {
        release: "current",
        path: "naming.md",
        sha256: "7bb03086d0dfbf2641f3f64534e5f437faa40e75be4097d3fd12bc41d9ce9a8f",
    },
    TemplateDigest {
        release: "current",
        path: "observability.md",
        sha256: "1fde0428ce732d01623d391ba02f63b6412619cb8f4afe3ece27e1a7e984ae29",
    },
    TemplateDigest {
        release: "current",
        path: "performance.md",
        sha256: "6ab1947d0a154be4835519b877ab680d0b693968e83a094fdb90b835a623c3a7",
    },
    TemplateDigest {
        release: "current",
        path: "python.md",
        sha256: "7db80d2ae31e4f75acdbc4c4ba76ad7860f3049e6cc00ac80f7de8b735dfcfda",
    },
    TemplateDigest {
        release: "current",
        path: "react.md",
        sha256: "d02e78302c784f569979babd833081c407d66ed5bb20260803b43627fc2dc950",
    },
    TemplateDigest {
        release: "current",
        path: "rust.md",
        sha256: "50750e8cee994095616adc2e4ae437bbce0e5bd43ad1b651b0f4892ea1ad2dbb",
    },
    TemplateDigest {
        release: "current",
        path: "security.md",
        sha256: "1931531f7c1676de9131c5c0c898774d5f5f9c7daed4cb4ad6f81403a440eb01",
    },
    TemplateDigest {
        release: "current",
        path: "shell.md",
        sha256: "595354bfed8e1196274b5cb49e59fc935fef202c8cab9a7225545d3f5328d22f",
    },
    TemplateDigest {
        release: "current",
        path: "sql.md",
        sha256: "d7b0aaca0c7306bcc9482ad69845973e5d89247898ad113ff400980a721bc205",
    },
    TemplateDigest {
        release: "current",
        path: "testing.md",
        sha256: "2774180e87bfd295f21649c332a70bfba6c62240fe31993fd1e4172c685aebf5",
    },
    TemplateDigest {
        release: "current",
        path: "typescript.md",
        sha256: "8fcd21005657e1329d5b35a87796d7d6c6752d41a1fe92e87445af31a19b176d",
    },
    TemplateDigest {
        release: "current",
        path: "web-ui.md",
        sha256: "7d31d2b6ce9699961484487ca5d4573f93f4af64bcb18c8b48228fc9c15856c7",
    },
    TemplateDigest {
        release: "current",
        path: "state-and-concurrency.md",
        sha256: "088f5e12847b82bbb928a456c7bc83e7d7a1ee0485806b94170549f98543cb00",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/core.md",
        sha256: "54722d57e2c49046f89daacf56bd96a6d89d75d409871c42300eb4bb1cb26063",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/go.md",
        sha256: "780b0caa949e293b1a4f0dc4c790cadaa6eadb8803f891f69ae0379ad4a487ae",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/python.md",
        sha256: "ef4944d4c838c97e5b0644b094248a6302abdb131639fe5780a06e0d247033eb",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/react.md",
        sha256: "bcf17919a8f392ab8b1e6943e1c8ddd3206810b418bc615d8396926cccb7d1db",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/rust.md",
        sha256: "40363e836f9ab846e6a679f48276f2dced69493998b4338847908465ca983061",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/sql.md",
        sha256: "6155a75145d01bae6a132ce148de22e0a19d6649d488044725e7277dc604d72d",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/testing.md",
        sha256: "d77a620d0c7b7d7dd89252a9aaa465215c4639a6039b4739ec800353c4e70041",
    },
    TemplateDigest {
        release: "current",
        path: "patterns/typescript.md",
        sha256: "cab37f490c02231344f71e74180afaabd6b7f1bcc35deae3265ba435cf153045",
    },
];

/// Digest for the currently rendered concatenated Codex guidance document.
#[cfg(test)]
pub(super) const CURRENT_GENERATED_DOCUMENT_DIGESTS: &[TemplateDigest] = &[TemplateDigest {
    release: "current",
    path: "AGENTS.md",
    sha256: "6dcbd55e8a5ae61a0ff547047b0967a0ebb69893c6e6c827db16f942bd499654",
}];

/// Return the recorded digest for one currently embedded template path.
#[cfg(test)]
pub(super) fn current_template_digest(path: &str) -> Option<&'static str> {
    CURRENT_TEMPLATE_DIGESTS
        .iter()
        .find(|record| record.path == path)
        .map(|record| record.sha256)
}
