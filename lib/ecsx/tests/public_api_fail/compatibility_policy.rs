use ecsx::CompatibilityPolicy;
use ecsx::document::CompatibilityPolicy as DocumentCompatibilityPolicy;

fn main() {
    let _ = CompatibilityPolicy::Preserve;
    let _ = DocumentCompatibilityPolicy::NormalizeToCurrent;
}
