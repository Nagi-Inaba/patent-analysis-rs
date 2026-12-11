use crate::errors::AnalysisContractError;

pub const COMPOSITION: &str = "composition.v1";

pub(crate) struct Advanced {
    pub roles: &'static [&'static str],
    pub variant: &'static str,
}

pub(crate) fn advanced(id: &str) -> Option<Advanced> {
    let (roles, variant): (&[&str], &str) = match id {
        "citation.v1" => (&["date_role", "label_role", "citation_role"], "points"),
        "compara.v1" => (&["x_role", "y_role", "group_role"], "matrix"),
        "cooccurrence.v1" => (&["category_role"], "matrix"),
        "collaboration-network.v1" => (&["category_role"], "network"),
        "entry-exit.v1" => (&["date_role", "category_role"], "points"),
        "growth-quadrant.v1" => (&["date_role", "category_role"], "quadrant"),
        "matrix-composition.v1" => (&["x_role", "y_role", "category_role"], "composition"),
        "new-entrants.v1" => (
            &["date_role", "applicant_role", "classification_role"],
            "matrix",
        ),
        "shared-involvement.v1" | "uniqueness.v1" => {
            (&["group_role", "item_role"], "grouped-metrics")
        }
        "inventor-tracking.v1" => (&["date_role", "inventor_role", "applicant_role"], "network"),
        _ => return None,
    };
    Some(Advanced { roles, variant })
}

#[derive(Clone, Copy)]
pub(crate) enum PortfolioAnalysis {
    Rta,
    Diversity,
    Footprint,
    Whitespace,
}

impl PortfolioAnalysis {
    pub fn role_parameters(self) -> &'static [&'static str] {
        match self {
            Self::Rta => &["applicant_role", "classification_role"],
            Self::Diversity => &["category_role", "group_role", "date_role"],
            Self::Footprint => &["family_role", "applicant_role", "country_role"],
            Self::Whitespace => &["row_role", "col_role", "applicant_role"],
        }
    }

    pub fn variant(self) -> &'static str {
        match self {
            Self::Rta | Self::Footprint | Self::Whitespace => "matrix",
            Self::Diversity => "grouped-metrics",
        }
    }
}

pub(crate) fn portfolio(id: &str) -> Option<PortfolioAnalysis> {
    match id {
        "rta.v1" => Some(PortfolioAnalysis::Rta),
        "portfolio-diversity.v1" => Some(PortfolioAnalysis::Diversity),
        "family-footprint.v1" => Some(PortfolioAnalysis::Footprint),
        "whitespace.v1" => Some(PortfolioAnalysis::Whitespace),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum TextAnalysis {
    Keywords,
    Cooccurrence,
    Representatives,
}

impl TextAnalysis {
    pub fn variant(self) -> &'static str {
        match self {
            Self::Keywords => "grouped-metrics",
            Self::Cooccurrence => "network",
            Self::Representatives => "ranking",
        }
    }
}

pub(crate) fn text(id: &str) -> Option<TextAnalysis> {
    match id {
        "text-keywords.v1" => Some(TextAnalysis::Keywords),
        "text-cooccurrence.v1" => Some(TextAnalysis::Cooccurrence),
        "representative-patents.v1" => Some(TextAnalysis::Representatives),
        _ => None,
    }
}

pub fn supported(id: &str) -> Result<(), AnalysisContractError> {
    match id {
        COMPOSITION | "ranking.v1" | "ranking.v2" | "matrix.v1" | "timeline.v1" | "growth.v1"
        | "concentration.v1" | "lifecycle.v1" => Ok(()),
        id if advanced(id).is_some()
            || portfolio(id).is_some()
            || text(id).is_some()
            || crate::inventor::contract::variant(id).is_some() =>
        {
            Ok(())
        }

        _ => Err(AnalysisContractError(
            "unknown analysis_id for analysis contract v2",
        )),
    }
}
