//! Single source of truth for the app version shown in UI and update checks.

pub const VERSION: &str = "1.8.50";
pub const REPO: &str = "YouRanxi/dianmo";
/// Optional CNB.cool mirror repository (`group/repo`) for Tencent Cloud CDN
/// mainland China downloads. Set to e.g. `"YouRanxi/dianmo"` once the public
/// CNB mirror repo is created (keep in sync with `UpdateDownloadService.CNB_REPO`).
pub const CNB_REPO: &str = "";
