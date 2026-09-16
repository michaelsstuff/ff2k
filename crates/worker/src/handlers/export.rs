pub use export_engine::{handle_compile_epub, handle_compile_pdf};

#[cfg(test)]
mod tests {
    use shared::models::ContentRating;

    #[test]
    fn test_content_rating_display_name() {
        assert_eq!(ContentRating::General.display_name(), "General Audiences");
        assert_eq!(ContentRating::Teen.display_name(), "Teen And Up");
        assert_eq!(ContentRating::Mature.display_name(), "Mature");
        assert_eq!(ContentRating::Explicit.display_name(), "Explicit (18+)");
    }
}
