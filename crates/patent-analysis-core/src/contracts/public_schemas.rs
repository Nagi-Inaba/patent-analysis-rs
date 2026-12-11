pub(super) fn embedded_schema(name: &str) -> Option<&'static str> {
    let schema = match name {
        "text-keywords-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/text-keywords-parameters-v1.schema.json")
        }
        "text-keywords-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/text-keywords-result-v1.schema.json")
        }
        "text-cooccurrence-parameters-v1.schema.json" => {
            include_str!(
                "../../../../resources/schemas/text-cooccurrence-parameters-v1.schema.json"
            )
        }
        "text-cooccurrence-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/text-cooccurrence-result-v1.schema.json")
        }
        "representative-patents-parameters-v1.schema.json" => {
            include_str!(
                "../../../../resources/schemas/representative-patents-parameters-v1.schema.json"
            )
        }
        "representative-patents-result-v1.schema.json" => {
            include_str!(
                "../../../../resources/schemas/representative-patents-result-v1.schema.json"
            )
        }
        "whitespace-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/whitespace-parameters-v1.schema.json")
        }
        "whitespace-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/whitespace-result-v1.schema.json")
        }
        "rta-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/rta-parameters-v1.schema.json")
        }
        "rta-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/rta-result-v1.schema.json")
        }
        "portfolio-diversity-parameters-v1.schema.json" => {
            include_str!(
                "../../../../resources/schemas/portfolio-diversity-parameters-v1.schema.json"
            )
        }
        "portfolio-diversity-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/portfolio-diversity-result-v1.schema.json")
        }
        "family-footprint-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/family-footprint-parameters-v1.schema.json")
        }
        "family-footprint-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/family-footprint-result-v1.schema.json")
        }
        "advanced-chart-model-v1.schema.json" => {
            include_str!("../../../../resources/schemas/advanced-chart-model-v1.schema.json")
        }
        "advanced-projection-v1.schema.json" => {
            include_str!("../../../../resources/schemas/advanced-projection-v1.schema.json")
        }
        "advanced-render-spec-v1.schema.json" => {
            include_str!("../../../../resources/schemas/advanced-render-spec-v1.schema.json")
        }
        "advanced-renderer-response.schema.json" => {
            include_str!("../../../../resources/schemas/advanced-renderer-response.schema.json")
        }
        "analysis-error-v2.schema.json" => {
            include_str!("../../../../resources/schemas/analysis-error-v2.schema.json")
        }
        "analysis-result-v2.schema.json" => {
            include_str!("../../../../resources/schemas/analysis-result-v2.schema.json")
        }
        "analysis-result.schema.json" => {
            include_str!("../../../../resources/schemas/analysis-result.schema.json")
        }
        "analysis-spec-v2.schema.json" => {
            include_str!("../../../../resources/schemas/analysis-spec-v2.schema.json")
        }
        "analysis-spec.schema.json" => {
            include_str!("../../../../resources/schemas/analysis-spec.schema.json")
        }
        "categorical-chart-model-v1.schema.json" => {
            include_str!("../../../../resources/schemas/categorical-chart-model-v1.schema.json")
        }
        "categorical-render-spec-v1.schema.json" => {
            include_str!("../../../../resources/schemas/categorical-render-spec-v1.schema.json")
        }
        "citation-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/citation-parameters-v1.schema.json")
        }
        "citation-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/citation-result-v1.schema.json")
        }
        "collaboration-network-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/collaboration-network-parameters-v1.schema.json"
        ),
        "collaboration-network-result-v1.schema.json" => include_str!(
            "../../../../resources/schemas/collaboration-network-result-v1.schema.json"
        ),
        "compara-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/compara-parameters-v1.schema.json")
        }
        "compara-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/compara-result-v1.schema.json")
        }
        "composition-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/composition-parameters-v1.schema.json")
        }
        "composition-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/composition-result-v1.schema.json")
        }
        "concentration-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/concentration-parameters-v1.schema.json")
        }
        "concentration-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/concentration-result-v1.schema.json")
        }
        "cooccurrence-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/cooccurrence-parameters-v1.schema.json")
        }
        "cooccurrence-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/cooccurrence-result-v1.schema.json")
        }
        "entry-exit-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/entry-exit-parameters-v1.schema.json")
        }
        "entry-exit-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/entry-exit-result-v1.schema.json")
        }
        "growth-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/growth-parameters-v1.schema.json")
        }
        "growth-quadrant-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/growth-quadrant-parameters-v1.schema.json")
        }
        "growth-quadrant-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/growth-quadrant-result-v1.schema.json")
        }
        "growth-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/growth-result-v1.schema.json")
        }
        "inventor-activity-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-activity-parameters-v1.schema.json"
        ),
        "inventor-activity-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-activity-result-v1.schema.json")
        }
        "inventor-cluster-flow-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-cluster-flow-parameters-v1.schema.json"
        ),
        "inventor-cluster-flow-result-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-cluster-flow-result-v1.schema.json"
        ),
        "inventor-ego-network-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-ego-network-parameters-v1.schema.json"
        ),
        "inventor-ego-network-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-ego-network-result-v1.schema.json")
        }
        "inventor-impact-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-impact-parameters-v1.schema.json")
        }
        "inventor-impact-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-impact-result-v1.schema.json")
        }
        "inventor-mobility-evidence-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-mobility-evidence-parameters-v1.schema.json"
        ),
        "inventor-mobility-evidence-result-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-mobility-evidence-result-v1.schema.json"
        ),
        "inventor-mobility-flow-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-mobility-flow-parameters-v1.schema.json"
        ),
        "inventor-mobility-flow-result-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-mobility-flow-result-v1.schema.json"
        ),
        "inventor-mobility-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-mobility-parameters-v1.schema.json"
        ),
        "inventor-mobility-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-mobility-result-v1.schema.json")
        }
        "inventor-network-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-network-parameters-v1.schema.json")
        }
        "inventor-network-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-network-result-v1.schema.json")
        }
        "inventor-sidecar-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-sidecar-v1.schema.json")
        }
        "inventor-similarity-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-similarity-parameters-v1.schema.json"
        ),
        "inventor-similarity-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-similarity-result-v1.schema.json")
        }
        "inventor-technology-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-technology-parameters-v1.schema.json"
        ),
        "inventor-technology-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-technology-result-v1.schema.json")
        }
        "inventor-tracking-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/inventor-tracking-parameters-v1.schema.json"
        ),
        "inventor-tracking-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/inventor-tracking-result-v1.schema.json")
        }
        "lifecycle-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/lifecycle-parameters-v1.schema.json")
        }
        "lifecycle-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/lifecycle-result-v1.schema.json")
        }
        "matrix-chart-model-v1.schema.json" => {
            include_str!("../../../../resources/schemas/matrix-chart-model-v1.schema.json")
        }
        "matrix-composition-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/matrix-composition-parameters-v1.schema.json"
        ),
        "matrix-composition-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/matrix-composition-result-v1.schema.json")
        }
        "matrix-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/matrix-parameters-v1.schema.json")
        }
        "matrix-render-spec-v1.schema.json" => {
            include_str!("../../../../resources/schemas/matrix-render-spec-v1.schema.json")
        }
        "matrix-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/matrix-result-v1.schema.json")
        }
        "new-entrants-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/new-entrants-parameters-v1.schema.json")
        }
        "new-entrants-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/new-entrants-result-v1.schema.json")
        }
        "normalization-v1.schema.json" => {
            include_str!("../../../../resources/schemas/normalization-v1.schema.json")
        }
        "operation.schema.json" => {
            include_str!("../../../../resources/schemas/operation.schema.json")
        }
        "points-chart-model-v1.schema.json" => {
            include_str!("../../../../resources/schemas/points-chart-model-v1.schema.json")
        }
        "points-render-spec-v1.schema.json" => {
            include_str!("../../../../resources/schemas/points-render-spec-v1.schema.json")
        }
        "points-renderer-response.schema.json" => {
            include_str!("../../../../resources/schemas/points-renderer-response.schema.json")
        }
        "population-v1.schema.json" => {
            include_str!("../../../../resources/schemas/population-v1.schema.json")
        }
        "ranking-parameters-v2.schema.json" => {
            include_str!("../../../../resources/schemas/ranking-parameters-v2.schema.json")
        }
        "ranking-result-v2.schema.json" => {
            include_str!("../../../../resources/schemas/ranking-result-v2.schema.json")
        }
        "shared-involvement-parameters-v1.schema.json" => include_str!(
            "../../../../resources/schemas/shared-involvement-parameters-v1.schema.json"
        ),
        "shared-involvement-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/shared-involvement-result-v1.schema.json")
        }
        "timeline-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/timeline-parameters-v1.schema.json")
        }
        "timeline-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/timeline-result-v1.schema.json")
        }
        "uniqueness-parameters-v1.schema.json" => {
            include_str!("../../../../resources/schemas/uniqueness-parameters-v1.schema.json")
        }
        "uniqueness-result-v1.schema.json" => {
            include_str!("../../../../resources/schemas/uniqueness-result-v1.schema.json")
        }
        _ => return None,
    };
    Some(schema)
}
