//! Pure conversion helpers between reactor's backend-facing types and
//! the underlying `Microsoft.UI.Xaml` types. These are free functions
//! that touch neither `WinUIBackend` state nor the `Handle` enum - see
//! `winui/backend/mod.rs` for the dispatch tables and `Handle`-aware
//! helpers.

use super::*;

pub(super) fn to_xaml_gridlength(v: GridLength) -> Result<bindings::GridLength> {
    use bindings::GridUnitType;
    match v {
        GridLength::Auto => Ok(bindings::GridLength {
            value: 0.0,
            grid_unit_type: GridUnitType::Auto,
        }),
        GridLength::Pixel(v) => Ok(bindings::GridLength {
            value: v,
            grid_unit_type: GridUnitType::Pixel,
        }),
        GridLength::Star(v) => Ok(bindings::GridLength {
            value: v,
            grid_unit_type: GridUnitType::Star,
        }),
    }
}

pub(super) fn solid_brush(c: Color) -> Result<bindings::SolidColorBrush> {
    let brush = bindings::SolidColorBrush::new()?;
    brush.SetColor(c)?;
    Ok(brush)
}

pub(super) fn string_as_textblock(s: &str) -> Result<bindings::TextBlock> {
    let tb = bindings::TextBlock::new()?;
    tb.SetText(s)?;
    Ok(tb)
}

/// Builds the WinUI `ImageSource` for a URI, dispatching to `SvgImageSource`
/// or `BitmapImage` by extension.
pub(super) fn image_source_for_uri(uri: &str) -> Result<bindings::ImageSource> {
    let xaml_uri = bindings::Uri::CreateUri(uri)?;
    if is_svg_uri(uri) {
        let svg = bindings::SvgImageSource::new()?;
        svg.SetUriSource(&xaml_uri)?;
        svg.cast()
    } else {
        let bmp = bindings::BitmapImage::new()?;
        bmp.SetUriSource(&xaml_uri)?;
        bmp.cast()
    }
}

/// Builds the WinUI `IconElement` for an [`Icon`], dispatching to the matching
/// concrete type: `SymbolIcon`, `BitmapIcon`, `ImageIcon`, or `FontIcon`.
pub(super) fn build_icon_element(icon: &Icon) -> Result<bindings::IconElement> {
    match icon {
        Icon::Symbol(sym) => bindings::SymbolIcon::CreateInstanceWithSymbol(*sym)?.cast(),
        Icon::Bitmap { uri } => {
            let bitmap_icon = bindings::BitmapIcon::new()?;
            bitmap_icon.SetUriSource(&bindings::Uri::CreateUri(uri)?)?;
            // Render the source image in full color rather than tinting it to
            // the foreground brush (the WinUI default for a BitmapIcon).
            bitmap_icon.SetShowAsMonochrome(false)?;
            bitmap_icon.cast()
        }
        Icon::Svg { uri, width, height } => {
            let image_icon = bindings::ImageIcon::new()?;
            image_icon.SetSource(&image_source_for_uri(uri)?)?;
            let element: bindings::IFrameworkElement = image_icon.cast()?;
            element.SetWidth(*width)?;
            element.SetHeight(*height)?;
            image_icon.cast()
        }
        Icon::Font { glyph, family } => {
            let font_icon = bindings::FontIcon::new()?;
            font_icon.SetGlyph(glyph)?;
            if let Some(family) = family {
                font_icon.SetFontFamily(&bindings::FontFamily::CreateInstanceWithName(family)?)?;
            }
            font_icon.cast()
        }
    }
}

/// Builds the WinUI `IconSource` for an [`Icon`], for controls whose icon
/// slot takes an `IconSource` rather than an `IconElement` (e.g.
/// `TitleBar.IconSource`). Only `Bitmap`/`Svg` are supported so far - add
/// `SymbolIconSource`/`FontIconSource` if a caller needs them.
pub(super) fn build_icon_source(icon: &Icon) -> Result<bindings::IconSource> {
    match icon {
        Icon::Bitmap { uri } | Icon::Svg { uri, .. } => {
            let source = bindings::ImageIconSource::new()?;
            source.SetImageSource(&image_source_for_uri(uri)?)?;
            source.cast()
        }
        Icon::Symbol(_) | Icon::Font { .. } => {
            unreachable!("build_icon_source: Symbol/Font IconSource not implemented yet")
        }
    }
}

/// Builds a horizontal `StackPanel` of an `Image` (sized to `width`x`height`
/// when given) plus a label `TextBlock`, for use as a `NavigationViewItem`'s
/// `Content` in place of `Icon`+`SetIcon` - `NavigationViewItemPresenter`
/// clamps `IconElement`s to a fixed 16x16 box regardless of their own
/// `Width`/`Height` (a long-standing WinUI limitation, microsoft-ui-xaml#1710),
/// so a plain `Image` in `Content` is the only way to render it larger.
fn build_icon_label_content(
    uri: &str,
    size: Option<(f64, f64)>,
    label: &str,
) -> Result<bindings::StackPanel> {
    let panel = bindings::StackPanel::new()?;
    panel.SetOrientation(Orientation::Horizontal)?;
    panel.SetSpacing(12.0)?;

    let image = bindings::Image::new()?;
    image.SetSource(&image_source_for_uri(uri)?)?;
    if let Some((width, height)) = size {
        let element: bindings::IFrameworkElement = image.cast()?;
        element.SetWidth(width)?;
        element.SetHeight(height)?;
    }
    let children = panel.cast::<bindings::IPanel>()?.Children()?;
    children.Append(&image)?;
    children.Append(&string_as_textblock(label)?)?;

    Ok(panel)
}

pub(super) fn build_nav_view_item(item: &NavViewItem) -> Result<windows_core::IInspectable> {
    if item.is_header {
        let h = bindings::NavigationViewItemHeader::new()?;
        let tb = string_as_textblock(&item.content)?;
        h.cast::<bindings::IContentControl>()?.SetContent(&tb)?;
        return h.cast();
    }
    let nv_item = bindings::NavigationViewItem::new()?;
    let content_control = nv_item.cast::<bindings::IContentControl>()?;
    match &item.icon {
        Some(Icon::Bitmap { uri }) => {
            content_control.SetContent(&build_icon_label_content(uri, None, &item.content)?)?;
        }
        Some(Icon::Svg { uri, width, height }) => {
            content_control.SetContent(&build_icon_label_content(
                uri,
                Some((*width, *height)),
                &item.content,
            )?)?;
        }
        Some(icon) => {
            content_control.SetContent(&string_as_textblock(&item.content)?)?;
            nv_item.SetIcon(&build_icon_element(icon)?)?;
        }
        None => {
            content_control.SetContent(&string_as_textblock(&item.content)?)?;
        }
    }
    let tag = item.tag.clone().unwrap_or_else(|| item.content.clone());
    let tag_inspectable = windows_reference::IReference::from(tag.as_str());
    nv_item
        .cast::<bindings::IFrameworkElement>()?
        .SetTag(&tag_inspectable)?;
    if !item.children.is_empty() {
        let menu = nv_item
            .cast::<bindings::INavigationViewItem2>()?
            .MenuItems()?;
        for child in &item.children {
            let child_obj = build_nav_view_item(child)?;
            menu.Append(&child_obj)?;
        }
    }
    nv_item.cast()
}

fn nav_item_tag(item: &bindings::NavigationViewItem) -> Option<String> {
    item.cast::<bindings::IFrameworkElement>()
        .ok()?
        .Tag()
        .ok()?
        .cast::<windows_reference::IReference<windows_core::HSTRING>>()
        .ok()?
        .Value()
        .ok()
        .map(|s| s.to_string_lossy())
}

pub(super) fn select_nav_item_by_tag(nv: &bindings::NavigationView, tag: &str) -> Result<()> {
    // Re-asserting `SelectedItem` on every re-render (even to the item that's
    // already selected) collapses the selection indicator's slide animation,
    // since WinUI's own click handling already set it and started animating
    // by the time this runs. Only call `SetSelectedItem` on an actual change.
    if let Ok(current) = nv.SelectedItem()
        && let Ok(current_item) = current.cast::<bindings::NavigationViewItem>()
        && nav_item_tag(&current_item).as_deref() == Some(tag)
    {
        return Ok(());
    }

    for obj in nv.MenuItems()?.into_iter().chain(nv.FooterMenuItems()?) {
        let Ok(item) = obj.cast::<bindings::NavigationViewItem>() else {
            continue;
        };
        if nav_item_tag(&item).as_deref() == Some(tag) {
            let inspectable: windows_core::IInspectable = item.cast()?;
            return nv.SetSelectedItem(&inspectable);
        }
        if let Ok(children) = item.cast::<bindings::INavigationViewItem2>()?.MenuItems() {
            for child_obj in &children {
                let Ok(child) = child_obj.cast::<bindings::NavigationViewItem>() else {
                    continue;
                };
                if nav_item_tag(&child).as_deref() == Some(tag) {
                    let inspectable: windows_core::IInspectable = child.cast()?;
                    return nv.SetSelectedItem(&inspectable);
                }
            }
        }
    }
    Ok(())
}

/// Build a `MenuFlyoutItemBase` from a [`MenuItemDef`].
pub(super) fn build_menu_flyout_item_base(
    def: &MenuItemDef,
) -> Result<bindings::MenuFlyoutItemBase> {
    match def {
        MenuItemDef::Item { text, is_enabled } => {
            let item = bindings::MenuFlyoutItem::new()?;
            item.SetText(text)?;
            item.cast::<bindings::IControl>()?
                .SetIsEnabled(*is_enabled)?;
            item.cast()
        }
        MenuItemDef::Separator => {
            let sep = bindings::MenuFlyoutSeparator::new()?;
            sep.cast()
        }
        MenuItemDef::SubItem { text, children } => {
            let sub = bindings::MenuFlyoutSubItem::new()?;
            sub.SetText(text)?;
            let sub_items = sub.Items()?;
            for child in children {
                let child_item = build_menu_flyout_item_base(child)?;
                sub_items.Append(&child_item)?;
            }
            sub.cast()
        }
    }
}

/// Recursively build a `TreeViewNode` from a [`TreeNodeDef`].
pub(super) fn build_tree_view_node(def: &TreeNodeDef) -> Result<bindings::TreeViewNode> {
    let node = bindings::TreeViewNode::new()?;
    let content: windows_core::IInspectable =
        windows_reference::IReference::<windows_core::HSTRING>::from(windows_core::HSTRING::from(
            &def.text,
        ))
        .cast()?;
    node.SetContent(&content)?;
    node.SetIsExpanded(def.is_expanded)?;
    if !def.children.is_empty() {
        let children = node.Children()?;
        for child_def in &def.children {
            let child_node = build_tree_view_node(child_def)?;
            children.Append(&child_node)?;
        }
    }
    Ok(node)
}

/// Builds a WinUI `ICommandBarElement` from a [`CommandBarCommandDef`].
pub(super) fn build_command_bar_element(
    def: &CommandBarCommandDef,
) -> Result<bindings::ICommandBarElement> {
    match def {
        CommandBarCommandDef::Button { label, icon } => {
            let btn = bindings::AppBarButton::new()?;
            btn.SetLabel(label)?;
            if let Some(icon) = icon {
                let icon_elem = build_icon_element(icon)?;
                btn.SetIcon(&icon_elem)?;
            }
            btn.cast()
        }
        CommandBarCommandDef::Toggle { label, icon } => {
            let btn = bindings::AppBarToggleButton::new()?;
            btn.SetLabel(label)?;
            if let Some(icon) = icon {
                let icon_elem = build_icon_element(icon)?;
                btn.SetIcon(&icon_elem)?;
            }
            btn.cast()
        }
        CommandBarCommandDef::Separator => {
            let sep = bindings::AppBarSeparator::new()?;
            sep.cast()
        }
    }
}
