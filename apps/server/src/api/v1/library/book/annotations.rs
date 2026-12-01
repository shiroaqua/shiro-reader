use axum::{Json, extract::Path, http::StatusCode};
use axum_extra::extract::Query;
use shiro_http_contract::{ChangeBookmarkLabelRequest, SectionFilterQuery};

use crate::{
    api::extractors::auth::RoutedState,
    application::library::book::{
        commands::{
            ChangeBookmarkLabelCommand, ChangeHighlightAppearanceCommand,
            ClearBookmarkLabelCommand, CreateBookmarkCommand, CreateHighlightCommand,
            DeleteBookmarkCommand, DeleteHighlightCommand,
        },
        dto::{
            BookmarkOutput, ChangeHighlightAppearanceRequest, CreateBookmarkRequest,
            CreateHighlightRequest, HighlightOutput,
        },
        queries::{
            GetBookmarkQuery, GetHighlightQuery, ListBookmarksQuery, ListHighlightsQuery,
        },
    },
    error::AppError,
};

pub async fn create_bookmark(
    state: RoutedState,
    Path(book_id): Path<String>,
    Json(request): Json<CreateBookmarkRequest>,
) -> Result<(StatusCode, Json<BookmarkOutput>), AppError> {
    let output = state
        .book_command_service()
        .create_bookmark(CreateBookmarkCommand {
            book_id,
            locator: request.locator,
            progression: request.progression,
            label: request.label,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(output)))
}

pub async fn list_bookmarks(
    state: RoutedState,
    Path(book_id): Path<String>,
    Query(query): Query<SectionFilterQuery>,
) -> Result<Json<Vec<BookmarkOutput>>, AppError> {
    let output = state
        .book_query_service()
        .list_bookmarks(ListBookmarksQuery {
            book_id,
            href: query.href,
            page_index: query.page_index,
        })
        .await?;
    Ok(Json(output))
}

pub async fn get_bookmark(
    state: RoutedState,
    Path((book_id, bookmark_id)): Path<(String, String)>,
) -> Result<Json<BookmarkOutput>, AppError> {
    let output = state
        .book_query_service()
        .get_bookmark(GetBookmarkQuery {
            book_id,
            bookmark_id,
        })
        .await?;
    Ok(Json(output))
}

pub async fn change_bookmark_label(
    state: RoutedState,
    Path((book_id, bookmark_id)): Path<(String, String)>,
    Json(request): Json<ChangeBookmarkLabelRequest>,
) -> Result<Json<BookmarkOutput>, AppError> {
    let output = state
        .book_command_service()
        .change_bookmark_label(ChangeBookmarkLabelCommand {
            book_id,
            bookmark_id,
            label: request.label,
        })
        .await?;
    Ok(Json(output))
}

pub async fn clear_bookmark_label(
    state: RoutedState,
    Path((book_id, bookmark_id)): Path<(String, String)>,
) -> Result<Json<BookmarkOutput>, AppError> {
    let output = state
        .book_command_service()
        .clear_bookmark_label(ClearBookmarkLabelCommand {
            book_id,
            bookmark_id,
        })
        .await?;
    Ok(Json(output))
}

pub async fn delete_bookmark(
    state: RoutedState,
    Path((book_id, bookmark_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    state
        .book_command_service()
        .delete_bookmark(DeleteBookmarkCommand {
            book_id,
            bookmark_id,
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_highlight(
    state: RoutedState,
    Path(book_id): Path<String>,
    Json(request): Json<CreateHighlightRequest>,
) -> Result<(StatusCode, Json<HighlightOutput>), AppError> {
    let output = state
        .book_command_service()
        .create_highlight(CreateHighlightCommand {
            book_id,
            locator: request.locator,
            progression: request.progression,
            quote: request.quote,
            appearance: request.appearance,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(output)))
}

pub async fn list_highlights(
    state: RoutedState,
    Path(book_id): Path<String>,
    Query(query): Query<SectionFilterQuery>,
) -> Result<Json<Vec<HighlightOutput>>, AppError> {
    let output = state
        .book_query_service()
        .list_highlights(ListHighlightsQuery {
            book_id,
            href: query.href,
            page_index: query.page_index,
        })
        .await?;
    Ok(Json(output))
}

pub async fn get_highlight(
    state: RoutedState,
    Path((book_id, highlight_id)): Path<(String, String)>,
) -> Result<Json<HighlightOutput>, AppError> {
    let output = state
        .book_query_service()
        .get_highlight(GetHighlightQuery {
            book_id,
            highlight_id,
        })
        .await?;
    Ok(Json(output))
}

pub async fn change_highlight_appearance(
    state: RoutedState,
    Path((book_id, highlight_id)): Path<(String, String)>,
    Json(request): Json<ChangeHighlightAppearanceRequest>,
) -> Result<Json<HighlightOutput>, AppError> {
    let output = state
        .book_command_service()
        .change_highlight_appearance(ChangeHighlightAppearanceCommand {
            book_id,
            highlight_id,
            appearance: request.into(),
        })
        .await?;
    Ok(Json(output))
}

pub async fn delete_highlight(
    state: RoutedState,
    Path((book_id, highlight_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    state
        .book_command_service()
        .delete_highlight(DeleteHighlightCommand {
            book_id,
            highlight_id,
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
