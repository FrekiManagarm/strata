//! Similarity search over a pgvector column, and its 2D projection.

/// Distance operator used for nearest-neighbor search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Cosine,
    L2,
    InnerProduct,
}

impl Metric {
    pub fn name(self) -> &'static str {
        match self {
            Metric::Cosine => "Cosine",
            Metric::L2 => "L2",
            Metric::InnerProduct => "Inner product",
        }
    }

    /// The pgvector operator.
    pub fn operator(self) -> &'static str {
        match self {
            Metric::Cosine => "<=>",
            Metric::L2 => "<->",
            Metric::InnerProduct => "<#>",
        }
    }

    /// Cycle order of the toolbar button.
    pub fn next(self) -> Self {
        match self {
            Metric::Cosine => Metric::L2,
            Metric::L2 => Metric::InnerProduct,
            Metric::InnerProduct => Metric::Cosine,
        }
    }
}

/// How embeddings are flattened to 2D for display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Umap,
    Pca,
}

impl Projection {
    pub fn name(self) -> &'static str {
        match self {
            Projection::Umap => "UMAP",
            Projection::Pca => "PCA",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Projection::Umap => Projection::Pca,
            Projection::Pca => Projection::Umap,
        }
    }
}

/// Neighbor counts offered by the toolbar, in cycle order.
pub const K_CHOICES: [usize; 3] = [5, 8, 12];

#[derive(Clone, Debug, PartialEq)]
pub struct NeighborQuery {
    pub text: String,
    pub metric: Metric,
    pub k: usize,
    /// Sources left out of the search (`WHERE source <> …`).
    pub excluded_sources: Vec<String>,
    pub projection: Projection,
}

impl NeighborQuery {
    /// The statement shown under "Query" (`$1` is the query embedding).
    pub fn to_sql(&self, table: &str, column: &str) -> String {
        let op = self.metric.operator();
        let quoted: Vec<String> = self.excluded_sources.iter().map(|s| super::sql::quote(s)).collect();
        let filter = match quoted.as_slice() {
            [] => String::new(),
            [one] => format!("WHERE source <> {one}\n"),
            many => format!("WHERE source NOT IN ({})\n", many.join(", ")),
        };
        format!(
            "SELECT id, title, {column} {op} $1 AS distance\nFROM {table}\n{filter}ORDER BY {column} {op} $1\nLIMIT {};",
            self.k
        )
    }
}

/// A stored chunk returned as a neighbor.
#[derive(Clone, Debug)]
pub struct Chunk {
    pub id: String,
    pub title: String,
    pub source: String,
    /// Score in the metric's own unit (similarity or distance).
    pub score: f32,
    pub tokens: u32,
    /// Position in the projection, in percent of the plot (0–100).
    pub x: f32,
    pub y: f32,
    /// Set when the chunk comes from an outdated source, e.g. `Some("2024")`.
    pub outdated: Option<String>,
    pub text: String,
}

/// A background point of the projection.
#[derive(Clone, Debug)]
pub struct CloudPoint {
    pub x: f32,
    pub y: f32,
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct VectorSearch {
    pub neighbors: Vec<Chunk>,
    pub cloud: Vec<CloudPoint>,
    /// Where the query itself lands in the projection (percent).
    pub query_point: (f32, f32),
}

impl VectorSearch {
    /// How many neighbors come from outdated sources: when some do and some
    /// don't, retrieval is mixing contradicting versions of the content.
    pub fn outdated_count(&self) -> usize {
        self.neighbors.iter().filter(|c| c.outdated.is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_uses_metric_operator_and_exclusions() {
        let q = NeighborQuery {
            text: "x".into(),
            metric: Metric::L2,
            k: 5,
            excluded_sources: vec!["faq_v1".into()],
            projection: Projection::Umap,
        };
        assert_eq!(
            q.to_sql("public.documents", "embedding"),
            "SELECT id, title, embedding <-> $1 AS distance\nFROM public.documents\nWHERE source <> 'faq_v1'\nORDER BY embedding <-> $1\nLIMIT 5;"
        );
    }
}
