use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const COMMERCE_CURRENCY_WON: &str = "won";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Component {
    SimpleText(SimpleText),
    SimpleImage(SimpleImage),
    TextCard(TextCard),
    BasicCard(BasicCard),
    CommerceCard(CommerceCard),
    ListCard(ListCard),
    ItemCard(ItemCard),
    Carousel(Carousel),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimpleText {
    pub text: String,
}

impl SimpleText {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleImage {
    pub image_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
}

impl SimpleImage {
    pub fn new(image_url: impl Into<String>) -> Self {
        Self {
            image_url: image_url.into(),
            alt_text: None,
        }
    }

    #[must_use]
    pub fn with_alt_text(mut self, alt_text: impl Into<String>) -> Self {
        self.alt_text = Some(alt_text.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonLayout {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    #[serde(flatten)]
    pub action: ButtonAction,
}

impl Button {
    pub fn new(label: impl Into<String>, action: ButtonAction) -> Self {
        Self {
            label: label.into(),
            action,
        }
    }

    pub fn message(label: impl Into<String>, message_text: impl Into<String>) -> Self {
        Self::new(
            label,
            ButtonAction::Message {
                message_text: message_text.into(),
                extra: None,
            },
        )
    }

    pub fn web_link(label: impl Into<String>, web_link_url: impl Into<String>) -> Self {
        Self::new(
            label,
            ButtonAction::WebLink {
                web_link_url: web_link_url.into(),
            },
        )
    }

    pub fn phone(label: impl Into<String>, phone_number: impl Into<String>) -> Self {
        Self::new(
            label,
            ButtonAction::Phone {
                phone_number: phone_number.into(),
            },
        )
    }

    pub fn message_with_extra(
        label: impl Into<String>,
        message_text: impl Into<String>,
        extra: Map<String, Value>,
    ) -> Self {
        Self::new(
            label,
            ButtonAction::Message {
                message_text: message_text.into(),
                extra: Some(extra),
            },
        )
    }

    pub fn share(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Share)
    }

    pub fn operator(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Operator)
    }

    pub fn invite(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Invite)
    }

    pub fn mention(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Mention)
    }

    pub fn invite_member(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::InviteMember)
    }

    pub fn settings(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Settings)
    }

    pub fn guide(label: impl Into<String>) -> Self {
        Self::new(label, ButtonAction::Guide)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
#[non_exhaustive]
pub enum ButtonAction {
    Message {
        #[serde(rename = "messageText")]
        message_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<Map<String, Value>>,
    },
    WebLink {
        #[serde(rename = "webLinkUrl")]
        web_link_url: String,
    },
    Phone {
        #[serde(rename = "phoneNumber")]
        phone_number: String,
    },
    Share,
    Operator,
    Invite,
    Mention,
    InviteMember,
    Settings,
    Guide,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thumbnail {
    pub image_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_ratio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
}

impl Thumbnail {
    pub fn new(image_url: impl Into<String>) -> Self {
        Self {
            image_url: image_url.into(),
            link: None,
            fixed_ratio: None,
            alt_text: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub nickname: String,
    pub image_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextCard {
    pub title: String,
    pub description: String,
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_layout: Option<ButtonLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasicCard {
    pub title: String,
    pub description: String,
    pub thumbnail: Thumbnail,
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_layout: Option<ButtonLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommerceCard {
    pub price: i64,
    pub currency: String,
    pub thumbnails: [Thumbnail; 1],
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discount: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discount_rate: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discounted_price: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_layout: Option<ButtonLayout>,
}

impl CommerceCard {
    pub fn won(price: i64, thumbnail: Thumbnail, buttons: Vec<Button>) -> Self {
        Self {
            price,
            currency: COMMERCE_CURRENCY_WON.to_owned(),
            thumbnails: [thumbnail],
            buttons,
            title: None,
            description: None,
            discount: None,
            discount_rate: None,
            discounted_price: None,
            profile: None,
            button_layout: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum ListItemAction {
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ListItemAction>,
}

impl ListItem {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            image_url: None,
            link: None,
            description: None,
            message_text: None,
            extra: None,
            action: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCard {
    pub header: ListItem,
    pub items: Vec<ListItem>,
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_layout: Option<ButtonLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemListAlignment {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemHead {
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemCardHeader {
    Head(ItemHead),
    Profile(Profile),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageTitle {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEntry {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemListSummary {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCard {
    pub item_list: Vec<ItemEntry>,
    pub title: String,
    pub description: String,
    #[serde(flatten)]
    pub header: ItemCardHeader,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_title: Option<ImageTitle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_list_alignment: Option<ItemListAlignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_list_summary: Option<ItemListSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<Thumbnail>,
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_layout: Option<ButtonLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarouselHeader {
    pub title: String,
    pub description: String,
    pub thumbnail: Thumbnail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "items", rename_all = "camelCase")]
pub enum CarouselCards {
    BasicCard(Vec<BasicCard>),
    CommerceCard(Vec<CommerceCard>),
    ListCard(Vec<ListCard>),
    ItemCard(Vec<ItemCard>),
    TextCard(Vec<TextCard>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carousel {
    #[serde(flatten)]
    pub cards: CarouselCards,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<CarouselHeader>,
}
