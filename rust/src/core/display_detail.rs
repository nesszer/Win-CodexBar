//! Transient provider detail rows for display surfaces.
//!
//! These rows are intentionally separate from quota windows and inventory:
//! providers may report credit balances, subscription metadata, or other
//! values that must be shown without becoming quota math or persisted core
//! fetch state. Rows are validated once at construction and never re-checked
//! on the read path; the desktop bridge may export them as part of its
//! current display snapshot.
//!
//! Safety boundary: providers are trusted for display text the same way they
//! are trusted for `RateWindow` descriptions, `source_label`, and error
//! strings, which are all exported without a content scan. Construction
//! enforces only shape: non-empty, length-bounded, no control characters.

use crate::core::ProviderFetchResult;

/// Upper bound for points in one display chart (upstream #5667).
pub const MAX_DISPLAY_CHART_POINTS: usize = 31;

/// One transient provider detail row for display surfaces.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderDisplayDetail {
    id: String,
    section_title: Option<String>,
    title: String,
    value: String,
    secondary_value: Option<String>,
    progress: Option<ProviderDisplayProgress>,
    chart: Option<ProviderDisplayChart>,
    hides_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProviderDisplayProgress {
    used: f64,
    total: f64,
}

/// One point of a display chart (for example daily request counts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDisplayChartPoint {
    label: String,
    value: u64,
}

/// Optional chart carried by a display detail row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDisplayChart {
    points: Vec<ProviderDisplayChartPoint>,
}

impl ProviderDisplayDetail {
    /// Build a validated row: every text field non-empty, within its length
    /// bound, and free of control characters. Returns `None` on violation.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        value: impl Into<String>,
    ) -> Option<Self> {
        let row = Self {
            id: id.into(),
            section_title: None,
            title: title.into(),
            value: value.into(),
            secondary_value: None,
            progress: None,
            chart: None,
            hides_at: None,
        };
        let valid = is_display_shape(&row.id, 64)
            && Self::is_valid_title(&row.title)
            && is_display_shape(&row.value, 512);
        valid.then_some(row)
    }

    /// Attach an optional display section title; rejects invalid text.
    pub fn with_section_title(mut self, title: impl Into<String>) -> Option<Self> {
        let title = title.into();
        if !is_display_shape(&title, 128) {
            return None;
        }
        self.section_title = Some(title);
        Some(self)
    }

    /// Attach a validated secondary value; rejects invalid text.
    pub fn with_secondary_value(mut self, value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        if !is_display_shape(&value, 512) {
            return None;
        }
        self.secondary_value = Some(value);
        Some(self)
    }

    /// Whether `title` would be accepted as a row title, for providers that
    /// must reject a whole payload when any wire-supplied label is unusable.
    pub fn is_valid_title(title: &str) -> bool {
        is_display_shape(title, 128)
    }

    /// Attach a progress bar; rejects non-finite or non-positive ranges.
    pub fn with_progress(mut self, used: f64, total: f64) -> Option<Self> {
        if !(used.is_finite() && total.is_finite() && used >= 0.0 && total > 0.0) {
            return None;
        }
        self.progress = Some(ProviderDisplayProgress { used, total });
        Some(self)
    }

    /// Attach an optional chart (at most 31 points); rejects invalid labels
    /// or too many points.
    pub fn with_chart<S, I>(mut self, points: I) -> Option<Self>
    where
        S: Into<String>,
        I: IntoIterator<Item = (S, u64)>,
    {
        let points: Vec<ProviderDisplayChartPoint> = points
            .into_iter()
            .map(|(label, value)| ProviderDisplayChartPoint {
                label: label.into(),
                value,
            })
            .collect();
        if points.len() > MAX_DISPLAY_CHART_POINTS
            || !points
                .iter()
                .all(|point| is_display_shape(&point.label, 64))
        {
            return None;
        }
        self.chart = Some(ProviderDisplayChart { points });
        Some(self)
    }

    /// Hide this row at `at`, once its deadline passes.
    pub fn with_hides_at(mut self, at: chrono::DateTime<chrono::Utc>) -> Self {
        self.hides_at = Some(at);
        self
    }

    pub fn hides_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.hides_at
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn section_title(&self) -> Option<&str> {
        self.section_title.as_deref()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn secondary_value(&self) -> Option<&str> {
        self.secondary_value.as_deref()
    }

    pub fn progress(&self) -> Option<ProviderDisplayProgress> {
        self.progress
    }

    pub fn chart(&self) -> Option<&ProviderDisplayChart> {
        self.chart.as_ref()
    }
}

impl ProviderDisplayProgress {
    pub fn used(&self) -> f64 {
        self.used
    }

    pub fn total(&self) -> f64 {
        self.total
    }
}

impl ProviderDisplayChart {
    pub fn points(&self) -> &[ProviderDisplayChartPoint] {
        &self.points
    }
}

impl ProviderDisplayChartPoint {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn value(&self) -> u64 {
        self.value
    }
}

/// Display shape: non-empty, length-bounded, no control characters.
fn is_display_shape(value: &str, max_len: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max_len && value.chars().all(|c| !c.is_control())
}

impl ProviderFetchResult {
    /// Attach one validated transient detail row. Invalid rows are rejected
    /// here, at the construction boundary, not filtered on read.
    pub fn with_display_detail(mut self, detail: Option<ProviderDisplayDetail>) -> Self {
        if let Some(detail) = detail
            && !self.display_details.iter().any(|row| row.id == detail.id)
        {
            self.display_details.push(detail);
        }
        self
    }

    /// Attach several validated rows in order; see [`Self::with_display_detail`].
    pub fn with_display_details(
        self,
        details: impl IntoIterator<Item = ProviderDisplayDetail>,
    ) -> Self {
        details.into_iter().fold(self, |result, detail| {
            result.with_display_detail(Some(detail))
        })
    }

    pub fn display_details(&self) -> &[ProviderDisplayDetail] {
        &self.display_details
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_accepts_up_to_31_points() {
        let row = ProviderDisplayDetail::new("daily", "Daily requests", "2")
            .and_then(|row| {
                row.with_chart((0..MAX_DISPLAY_CHART_POINTS).map(|day| {
                    (
                        format!("2026-10-{:02}", day + 1),
                        u64::try_from(day).unwrap_or(0),
                    )
                }))
            })
            .expect("31 points are valid");
        let chart = row.chart().expect("chart attached");
        assert_eq!(chart.points().len(), MAX_DISPLAY_CHART_POINTS);
        assert_eq!(chart.points()[0].label(), "2026-10-01");
        assert_eq!(chart.points()[0].value(), 0);

        let too_many = ProviderDisplayDetail::new("daily", "Daily requests", "2").and_then(|row| {
            row.with_chart((0..=MAX_DISPLAY_CHART_POINTS).map(|day| ("x", day as u64)))
        });
        assert!(too_many.is_none());
    }

    #[test]
    fn chart_rejects_invalid_labels_and_rows_without_chart_report_none() {
        let row = ProviderDisplayDetail::new("daily", "Daily requests", "2").expect("valid row");
        assert!(row.chart().is_none());
        assert!(row.clone().with_chart([("", 1)]).is_none());
        assert!(row.clone().with_chart([("bad\nlabel", 1)]).is_none());
        assert!(
            row.with_chart([("2026-12-20", 3), ("2026-12-21", 5)])
                .is_some()
        );
    }
}
