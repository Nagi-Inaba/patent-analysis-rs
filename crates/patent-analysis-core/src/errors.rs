#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectError {
    Access,
    Read,
    DatasetBytes,
    Cells,
    Encoding,
    Format,
    Header,
    Rows,
    RankingExpansion,
    Invalid,
}

impl std::fmt::Display for InspectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Access => "input path is not permitted",
            Self::Read => "dataset cannot be read",
            Self::DatasetBytes => "dataset input exceeds published limits",
            Self::Cells => "csv input exceeds published limits",
            Self::Encoding => "dataset encoding is invalid",
            Self::Format => "dataset CSV format is invalid",
            Self::Header => "dataset header is invalid",
            Self::Rows => "dataset exceeds row limit",
            Self::RankingExpansion => "ranking expansion exceeds published limits",
            Self::Invalid => "input is invalid",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnalysisContractError(pub &'static str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolutionError {
    Invalid,
    MissingBinding,
    Missing,
    Ambiguous,
}

impl ResolutionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "resolution.invalid",
            Self::MissingBinding => "resolution.missing_binding",
            Self::Missing => "resolution.missing",
            Self::Ambiguous => "resolution.ambiguous",
        }
    }
}
