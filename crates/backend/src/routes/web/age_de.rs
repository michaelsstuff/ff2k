use axum::{
    http::header,
    response::{IntoResponse, Response},
};

pub async fn age_de_xml_handler() -> Response {
    let xml_content = r#"<?xml version="1.0" encoding="UTF-8"?>
<age-declaration xmlns="http://www.age-de.org/label/1.0/">
    <age-declaration-version>1.0</age-declaration-version>
    <re-rated>false</re-rated>
    <age-rating>
        <age-default>18</age-default>
        <label-version>1.0</label-version>
    </age-rating>
</age-declaration>
"#;

    (
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        xml_content,
    )
        .into_response()
}
