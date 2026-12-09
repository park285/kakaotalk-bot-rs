use thiserror::Error;

use super::component::{
    BasicCard, Button, ButtonAction, ButtonLayout, COMMERCE_CURRENCY_WON, Carousel, CarouselCards,
    CarouselHeader, CommerceCard, Component, ItemCard, ItemEntry, ItemListSummary, ListCard,
    SimpleImage, SimpleText, TextCard, Thumbnail,
};
use super::limits::{
    ALT_TEXT_MAX_CHARS, BASIC_CARD_DESCRIPTION_MAX_CHARS, BUTTON_LABEL_HORIZONTAL_TWO_MAX_CHARS,
    BUTTON_LABEL_MAX_CHARS, CARD_TITLE_MAX_CHARS, CAROUSEL_HEADER_DESCRIPTION_MAX_LINES,
    CAROUSEL_HEADER_TITLE_MAX_LINES, COMMERCE_DESCRIPTION_MAX_CHARS, COMMERCE_TITLE_MAX_CHARS,
    ITEM_CARD_CAROUSEL_DESCRIPTION_MAX_CHARS, ITEM_CARD_CAROUSEL_TITLE_MAX_CHARS,
    ITEM_CARD_DESCRIPTION_MAX_CHARS, ITEM_CARD_MAX_LINES, ITEM_CARD_TITLE_MAX_CHARS,
    ITEM_DESCRIPTION_MAX_LINES, ITEM_SUMMARY_DESCRIPTION_MAX_CHARS, ITEM_SUMMARY_TITLE_MAX_CHARS,
    ITEM_TITLE_MAX_CHARS, MAX_CAROUSEL_ITEMS, MAX_HORIZONTAL_BUTTONS, MAX_ITEM_CARD_CAROUSEL_ITEMS,
    MAX_ITEM_CARD_ITEMS, MAX_LIST_CARD_CAROUSEL_CARD_ITEMS, MAX_LIST_CARD_CAROUSEL_ITEMS,
    MAX_LIST_CARD_ITEMS, MAX_VERTICAL_BUTTONS, SIMPLE_TEXT_MAX_CHARS,
    TEXT_CARD_CAROUSEL_DESCRIPTION_MAX_CHARS, TEXT_CARD_DESCRIPTION_MAX_CHARS,
};
use super::message::{SKILL_RESPONSE_VERSION, SkillResponse};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ValidationError {
    #[error("unsupported skillResponse version `{actual}`; expected `{SKILL_RESPONSE_VERSION}`")]
    UnsupportedVersion { actual: String },
    #[error("{field} exceeds max length of {max} chars (got {actual})")]
    TextTooLong {
        field: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("{field} exceeds max of {max} line(s) (got {actual})")]
    TooManyLines {
        field: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("{field} requires at least {min} item(s) (got {actual})")]
    TooFewItems {
        field: &'static str,
        min: usize,
        actual: usize,
    },
    #[error("{field} allows at most {max} item(s) (got {actual})")]
    TooManyItems {
        field: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("unsupported commerceCard currency `{actual}`; expected `{COMMERCE_CURRENCY_WON}`")]
    InvalidCurrency { actual: String },
    #[error("carousel header is not supported for `{carousel_type}`")]
    UnsupportedCarouselHeader { carousel_type: &'static str },
    #[error("itemCard carousel cards must use the same header type and optional image fields")]
    InconsistentItemCardLayout,
    #[error("itemListSummary.description contains disallowed characters")]
    InvalidSummaryDescription,
    #[error("mentions are only supported when outputs contain at least one simpleText")]
    MentionsRequireSimpleText,
    #[error("extra field `{key}` is reserved for its typed setter")]
    ReservedExtraField { key: &'static str },
    #[error("{feature} is not supported in this chatroom type")]
    UnsupportedInChatroom { feature: &'static str },
}

#[derive(Clone, Copy)]
enum CardContext {
    Single,
    Carousel,
}

impl SkillResponse {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.version != SKILL_RESPONSE_VERSION {
            return Err(ValidationError::UnsupportedVersion {
                actual: self.version.clone(),
            });
        }
        for component in self.template.outputs.as_slice() {
            component.validate()?;
        }
        if self
            .extra
            .as_ref()
            .is_some_and(|extra| extra.fields.contains_key("mentions"))
        {
            return Err(ValidationError::ReservedExtraField { key: "mentions" });
        }
        let has_mentions = self
            .extra
            .as_ref()
            .and_then(|extra| extra.mentions.as_ref())
            .is_some_and(|mentions| !mentions.is_empty());
        if has_mentions && !self.has_simple_text() {
            return Err(ValidationError::MentionsRequireSimpleText);
        }
        Ok(())
    }

    pub fn validate_for_chatroom(&self, is_channel_chatroom: bool) -> Result<(), ValidationError> {
        self.validate()?;
        self.validate_chatroom_compatibility(is_channel_chatroom)
    }

    fn has_simple_text(&self) -> bool {
        self.template
            .outputs
            .as_slice()
            .iter()
            .any(|component| matches!(component, Component::SimpleText(_)))
    }

    fn validate_chatroom_compatibility(
        &self,
        is_channel_chatroom: bool,
    ) -> Result<(), ValidationError> {
        let has_quick_replies = self
            .template
            .quick_replies
            .as_ref()
            .is_some_and(|qr| !qr.is_empty());
        if has_quick_replies && !is_channel_chatroom {
            return Err(ValidationError::UnsupportedInChatroom {
                feature: "quickReplies",
            });
        }
        let has_mentions = self
            .extra
            .as_ref()
            .and_then(|extra| extra.mentions.as_ref())
            .is_some_and(|mentions| !mentions.is_empty());
        if has_mentions && is_channel_chatroom {
            return Err(ValidationError::UnsupportedInChatroom {
                feature: "mentions",
            });
        }
        for component in self.template.outputs.as_slice() {
            validate_component_chatroom(component, is_channel_chatroom)?;
        }
        Ok(())
    }
}

impl Component {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::SimpleText(card) => validate_simple_text(card),
            Self::SimpleImage(card) => validate_simple_image(card),
            Self::TextCard(card) => validate_text_card(card, CardContext::Single),
            Self::BasicCard(card) => validate_basic_card(card),
            Self::CommerceCard(card) => validate_commerce_card(card),
            Self::ListCard(card) => validate_list_card(card, CardContext::Single),
            Self::ItemCard(card) => validate_item_card(card, CardContext::Single),
            Self::Carousel(carousel) => validate_carousel(carousel),
        }
    }
}

fn check_max_chars(field: &'static str, text: &str, max: usize) -> Result<(), ValidationError> {
    let actual = text.chars().count();
    if actual > max {
        return Err(ValidationError::TextTooLong { field, max, actual });
    }
    Ok(())
}

fn check_max_lines(field: &'static str, text: &str, max: usize) -> Result<(), ValidationError> {
    let actual = text.split('\n').count();
    if actual > max {
        return Err(ValidationError::TooManyLines { field, max, actual });
    }
    Ok(())
}

fn validate_simple_text(card: &SimpleText) -> Result<(), ValidationError> {
    check_max_chars("simpleText.text", &card.text, SIMPLE_TEXT_MAX_CHARS)
}

fn validate_simple_image(card: &SimpleImage) -> Result<(), ValidationError> {
    if let Some(alt_text) = card.alt_text.as_deref() {
        check_max_chars("simpleImage.altText", alt_text, ALT_TEXT_MAX_CHARS)?;
    }
    Ok(())
}

fn validate_thumbnail(thumbnail: &Thumbnail) -> Result<(), ValidationError> {
    if let Some(alt_text) = thumbnail.alt_text.as_deref() {
        check_max_chars("thumbnail.altText", alt_text, ALT_TEXT_MAX_CHARS)?;
    }
    Ok(())
}

fn validate_buttons(
    buttons: &[Button],
    layout: Option<ButtonLayout>,
) -> Result<(), ValidationError> {
    let is_horizontal = matches!(layout, Some(ButtonLayout::Horizontal));
    let max_buttons = if is_horizontal {
        MAX_HORIZONTAL_BUTTONS
    } else {
        MAX_VERTICAL_BUTTONS
    };
    if buttons.len() > max_buttons {
        return Err(ValidationError::TooManyItems {
            field: "buttons",
            max: max_buttons,
            actual: buttons.len(),
        });
    }
    let max_label = if is_horizontal && buttons.len() == MAX_HORIZONTAL_BUTTONS {
        BUTTON_LABEL_HORIZONTAL_TWO_MAX_CHARS
    } else {
        BUTTON_LABEL_MAX_CHARS
    };
    for button in buttons {
        check_max_chars("button.label", &button.label, max_label)?;
    }
    Ok(())
}

fn validate_text_card(card: &TextCard, ctx: CardContext) -> Result<(), ValidationError> {
    check_max_chars("textCard.title", &card.title, CARD_TITLE_MAX_CHARS)?;
    match ctx {
        CardContext::Single => {
            let combined = card.title.chars().count() + card.description.chars().count();
            if combined > TEXT_CARD_DESCRIPTION_MAX_CHARS {
                return Err(ValidationError::TextTooLong {
                    field: "textCard.description",
                    max: TEXT_CARD_DESCRIPTION_MAX_CHARS,
                    actual: combined,
                });
            }
        }
        CardContext::Carousel => {
            check_max_chars(
                "textCard.description",
                &card.description,
                TEXT_CARD_CAROUSEL_DESCRIPTION_MAX_CHARS,
            )?;
        }
    }
    validate_buttons(&card.buttons, card.button_layout)
}

fn validate_basic_card(card: &BasicCard) -> Result<(), ValidationError> {
    check_max_chars("basicCard.title", &card.title, CARD_TITLE_MAX_CHARS)?;
    check_max_chars(
        "basicCard.description",
        &card.description,
        BASIC_CARD_DESCRIPTION_MAX_CHARS,
    )?;
    validate_thumbnail(&card.thumbnail)?;
    validate_buttons(&card.buttons, card.button_layout)
}

fn validate_commerce_card(card: &CommerceCard) -> Result<(), ValidationError> {
    if card.currency != COMMERCE_CURRENCY_WON {
        return Err(ValidationError::InvalidCurrency {
            actual: card.currency.clone(),
        });
    }
    if let Some(title) = card.title.as_deref() {
        check_max_chars("commerceCard.title", title, COMMERCE_TITLE_MAX_CHARS)?;
    }
    if let Some(description) = card.description.as_deref() {
        check_max_chars(
            "commerceCard.description",
            description,
            COMMERCE_DESCRIPTION_MAX_CHARS,
        )?;
    }
    validate_thumbnail(&card.thumbnails[0])?;
    validate_buttons(&card.buttons, card.button_layout)
}

fn validate_list_card(card: &ListCard, ctx: CardContext) -> Result<(), ValidationError> {
    let max_items = match ctx {
        CardContext::Single => MAX_LIST_CARD_ITEMS,
        CardContext::Carousel => MAX_LIST_CARD_CAROUSEL_CARD_ITEMS,
    };
    if card.items.len() > max_items {
        return Err(ValidationError::TooManyItems {
            field: "listCard.items",
            max: max_items,
            actual: card.items.len(),
        });
    }
    validate_buttons(&card.buttons, card.button_layout)
}

fn validate_item_entry(entry: &ItemEntry) -> Result<(), ValidationError> {
    check_max_chars("item.title", &entry.title, ITEM_TITLE_MAX_CHARS)?;
    check_max_lines(
        "item.description",
        &entry.description,
        ITEM_DESCRIPTION_MAX_LINES,
    )
}

const fn is_allowed_summary_char(ch: char) -> bool {
    ch.is_ascii_digit()
        || matches!(
            ch,
            ',' | '.' | ' ' | '₩' | '$' | '€' | '£' | '¥' | '원' | '₹' | '₽' | '₫' | '฿'
        )
}

fn validate_item_summary(summary: &ItemListSummary) -> Result<(), ValidationError> {
    check_max_chars(
        "itemListSummary.title",
        &summary.title,
        ITEM_SUMMARY_TITLE_MAX_CHARS,
    )?;
    check_max_chars(
        "itemListSummary.description",
        &summary.description,
        ITEM_SUMMARY_DESCRIPTION_MAX_CHARS,
    )?;
    if !summary.description.chars().all(is_allowed_summary_char) {
        return Err(ValidationError::InvalidSummaryDescription);
    }
    Ok(())
}

fn validate_item_card(card: &ItemCard, ctx: CardContext) -> Result<(), ValidationError> {
    let (max_items, max_title, max_desc) = match ctx {
        CardContext::Single => (
            MAX_ITEM_CARD_ITEMS,
            ITEM_CARD_TITLE_MAX_CHARS,
            ITEM_CARD_DESCRIPTION_MAX_CHARS,
        ),
        CardContext::Carousel => (
            MAX_ITEM_CARD_CAROUSEL_ITEMS,
            ITEM_CARD_CAROUSEL_TITLE_MAX_CHARS,
            ITEM_CARD_CAROUSEL_DESCRIPTION_MAX_CHARS,
        ),
    };
    if card.item_list.len() > max_items {
        return Err(ValidationError::TooManyItems {
            field: "itemCard.itemList",
            max: max_items,
            actual: card.item_list.len(),
        });
    }
    check_max_chars("itemCard.title", &card.title, max_title)?;
    check_max_lines("itemCard.title", &card.title, ITEM_CARD_MAX_LINES)?;
    check_max_chars("itemCard.description", &card.description, max_desc)?;
    check_max_lines(
        "itemCard.description",
        &card.description,
        ITEM_CARD_MAX_LINES,
    )?;
    for entry in &card.item_list {
        validate_item_entry(entry)?;
    }
    if let Some(summary) = card.item_list_summary.as_ref() {
        validate_item_summary(summary)?;
    }
    if let Some(thumbnail) = card.thumbnail.as_ref() {
        validate_thumbnail(thumbnail)?;
    }
    validate_buttons(&card.buttons, card.button_layout)
}

fn validate_carousel_header(header: &CarouselHeader) -> Result<(), ValidationError> {
    check_max_lines(
        "carouselHeader.title",
        &header.title,
        CAROUSEL_HEADER_TITLE_MAX_LINES,
    )?;
    check_max_lines(
        "carouselHeader.description",
        &header.description,
        CAROUSEL_HEADER_DESCRIPTION_MAX_LINES,
    )?;
    validate_thumbnail(&header.thumbnail)
}

fn validate_carousel(carousel: &Carousel) -> Result<(), ValidationError> {
    let (count, max_items, unsupported_header) = match &carousel.cards {
        CarouselCards::BasicCard(items) => (items.len(), MAX_CAROUSEL_ITEMS, None),
        CarouselCards::CommerceCard(items) => (items.len(), MAX_CAROUSEL_ITEMS, None),
        CarouselCards::ItemCard(items) => (items.len(), MAX_CAROUSEL_ITEMS, None),
        CarouselCards::ListCard(items) => {
            (items.len(), MAX_LIST_CARD_CAROUSEL_ITEMS, Some("listCard"))
        }
        CarouselCards::TextCard(items) => (items.len(), MAX_CAROUSEL_ITEMS, Some("textCard")),
    };
    if count == 0 {
        return Err(ValidationError::TooFewItems {
            field: "carousel.items",
            min: 1,
            actual: 0,
        });
    }
    if count > max_items {
        return Err(ValidationError::TooManyItems {
            field: "carousel.items",
            max: max_items,
            actual: count,
        });
    }
    if let Some(header) = carousel.header.as_ref() {
        if let Some(carousel_type) = unsupported_header {
            return Err(ValidationError::UnsupportedCarouselHeader { carousel_type });
        }
        validate_carousel_header(header)?;
    }
    validate_carousel_items(&carousel.cards)
}

fn validate_carousel_items(cards: &CarouselCards) -> Result<(), ValidationError> {
    match cards {
        CarouselCards::BasicCard(items) => items.iter().try_for_each(validate_basic_card),
        CarouselCards::CommerceCard(items) => items.iter().try_for_each(validate_commerce_card),
        CarouselCards::ListCard(items) => items
            .iter()
            .try_for_each(|card| validate_list_card(card, CardContext::Carousel)),
        CarouselCards::ItemCard(items) => validate_item_carousel(items),
        CarouselCards::TextCard(items) => items
            .iter()
            .try_for_each(|card| validate_text_card(card, CardContext::Carousel)),
    }
}

fn validate_item_carousel(cards: &[ItemCard]) -> Result<(), ValidationError> {
    if let Some(first) = cards.first() {
        for card in cards {
            if std::mem::discriminant(&card.header) != std::mem::discriminant(&first.header)
                || card.image_title.is_some() != first.image_title.is_some()
                || card.thumbnail.is_some() != first.thumbnail.is_some()
            {
                return Err(ValidationError::InconsistentItemCardLayout);
            }
            validate_item_card(card, CardContext::Carousel)?;
        }
    }
    Ok(())
}

const fn unsupported_button_action(
    action: &ButtonAction,
    is_channel_chatroom: bool,
) -> Option<&'static str> {
    if is_channel_chatroom {
        match action {
            ButtonAction::Invite => Some("button.action.invite"),
            ButtonAction::Mention => Some("button.action.mention"),
            ButtonAction::InviteMember => Some("button.action.inviteMember"),
            ButtonAction::Settings => Some("button.action.settings"),
            ButtonAction::Guide => Some("button.action.guide"),
            _ => None,
        }
    } else {
        match action {
            ButtonAction::Phone { .. } => Some("button.action.phone"),
            ButtonAction::Operator => Some("button.action.operator"),
            _ => None,
        }
    }
}

fn validate_buttons_chatroom(
    buttons: &[Button],
    is_channel_chatroom: bool,
) -> Result<(), ValidationError> {
    for button in buttons {
        if let Some(feature) = unsupported_button_action(&button.action, is_channel_chatroom) {
            return Err(ValidationError::UnsupportedInChatroom { feature });
        }
    }
    Ok(())
}

fn validate_component_chatroom(
    component: &Component,
    is_channel_chatroom: bool,
) -> Result<(), ValidationError> {
    match component {
        Component::SimpleText(_) | Component::SimpleImage(_) => Ok(()),
        Component::TextCard(card) => validate_buttons_chatroom(&card.buttons, is_channel_chatroom),
        Component::BasicCard(card) => validate_buttons_chatroom(&card.buttons, is_channel_chatroom),
        Component::CommerceCard(card) => {
            validate_buttons_chatroom(&card.buttons, is_channel_chatroom)
        }
        Component::ListCard(card) => validate_buttons_chatroom(&card.buttons, is_channel_chatroom),
        Component::ItemCard(card) => validate_buttons_chatroom(&card.buttons, is_channel_chatroom),
        Component::Carousel(carousel) => {
            if !is_channel_chatroom {
                return Err(ValidationError::UnsupportedInChatroom {
                    feature: "carousel",
                });
            }
            validate_carousel_buttons_chatroom(&carousel.cards)
        }
    }
}

fn validate_carousel_buttons_chatroom(cards: &CarouselCards) -> Result<(), ValidationError> {
    match cards {
        CarouselCards::BasicCard(items) => items
            .iter()
            .try_for_each(|c| validate_buttons_chatroom(&c.buttons, true)),
        CarouselCards::CommerceCard(items) => items
            .iter()
            .try_for_each(|c| validate_buttons_chatroom(&c.buttons, true)),
        CarouselCards::ListCard(items) => items
            .iter()
            .try_for_each(|c| validate_buttons_chatroom(&c.buttons, true)),
        CarouselCards::ItemCard(items) => items
            .iter()
            .try_for_each(|c| validate_buttons_chatroom(&c.buttons, true)),
        CarouselCards::TextCard(items) => items
            .iter()
            .try_for_each(|c| validate_buttons_chatroom(&c.buttons, true)),
    }
}
