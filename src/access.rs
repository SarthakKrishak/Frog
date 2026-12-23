//! Tells screen readers what's in Frog's own windows, through UI Automation. Pages have their
//! own from the engine. Nothing here runs until a program asks for it.

#![allow(non_upper_case_globals)]

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{implement, IUnknown, Error, Interface, Result, BOOL, BSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;

use crate::app::{self, App};
use crate::dispatch::later;
use crate::gfx::Rect;
use crate::window::{self, Hit};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Button,
    Tab,
    /// In a menu.
    Item,
    /// One of the address bar's suggestions.
    Choice,
    Text,
}

/// Something in a window that can be used or read.
#[derive(Clone, Debug)]
pub struct Part {
    /// The same for as long as the thing is there.
    pub id: i32,
    pub name: String,
    pub kind: Kind,
    /// In the window, in DIPs.
    pub rect: Rect,
    pub enabled: bool,
    /// The tab that's open, or the row the keyboard is on.
    pub current: bool,
    /// For switches, whether it's on.
    pub checked: Option<bool>,
    pub keys: String,
    pub hit: Hit,
}

impl Default for Part {
    fn default() -> Self {
        Self { id: 0, name: String::new(), kind: Kind::Button, rect: Rect::default(), enabled: true, current: false, checked: None, keys: String::new(), hit: Hit::None }
    }
}

/// Someone has asked, so changes are worth telling.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Answers WM_GETOBJECT. `None` if it's about something else.
pub fn provide(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    ASKED.store(true, Ordering::Relaxed);
    let root: IRawElementProviderSimple = Root { hwnd }.into();
    Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &root) })
}

/// Tells of news once whoever has the app is done with it, as they'll ask about it right away.
fn tell(f: impl FnOnce() -> Result<()> + 'static) {
    if ASKED.load(Ordering::Relaxed) {
        later(move || {
            if unsafe { UiaClientsAreListening() }.as_bool() {
                let _ = f();
            }
        });
    }
}

/// The parts of a window aren't what they were.
pub fn changed(hwnd: HWND) {
    if window::is_moving() {
        return;
    }
    tell(move || unsafe {
        let root: IRawElementProviderSimple = Root { hwnd }.into();
        let mut id = [UiaAppendRuntimeId as i32, 0];
        UiaRaiseStructureChangedEvent(&root, StructureChangeType_ChildrenInvalidated, id.as_mut_ptr(), id.len() as i32)
    });
}

/// The keyboard moved to a row of a menu.
pub fn focus(hwnd: HWND, row: Option<usize>) {
    let Some(row) = row else { return };
    tell(move || unsafe {
        let part: IRawElementProviderSimple = Element { hwnd, id: row as i32 + 1 }.into();
        UiaRaiseAutomationEvent(&part, UIA_AutomationFocusChangedEventId)
    });
}

/// Reads something out, instead of what was still to be read before it.
pub fn say(hwnd: Option<HWND>, text: &str) {
    let Some(hwnd) = hwnd else { return };
    let text = BSTR::from(text);
    tell(move || unsafe {
        let root: IRawElementProviderSimple = Root { hwnd }.into();
        UiaRaiseNotificationEvent(&root, NotificationKind_Other, NotificationProcessing_MostRecent, &text, &BSTR::from("frog"))
    });
}

fn parts(hwnd: HWND) -> Vec<Part> {
    app::try_with(|a| {
        let a: &App = a;
        match &a.popup {
            Some(p) if p.hwnd == hwnd => p.parts(),
            _ => a.windows.iter().find(|w| w.hwnd == hwnd).map(|w| window::parts(a, w)).unwrap_or_default(),
        }
    })
    .unwrap_or_default()
}

/// How UI Automation wants to hear "there is none".
fn none<T>() -> Result<T> {
    Err(Error::empty())
}

fn gone<T>() -> Result<T> {
    Err(Error::from_hresult(windows::core::HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)))
}

fn on_screen(hwnd: HWND, r: Rect) -> UiaRect {
    unsafe {
        let px = r.to_px(GetDpiForWindow(hwnd).max(96));
        let mut at = POINT { x: px.left, y: px.top };
        let _ = ClientToScreen(hwnd, &mut at);
        UiaRect { left: at.x as f64, top: at.y as f64, width: (px.right - px.left) as f64, height: (px.bottom - px.top) as f64 }
    }
}

// They only work on the window's own thread, so they mustn't be called from any other.
#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot, Agile = false)]
struct Root {
    hwnd: HWND,
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IInvokeProvider, ISelectionItemProvider, IToggleProvider, Agile = false)]
struct Element {
    hwnd: HWND,
    id: i32,
}

const OPTIONS: ProviderOptions = ProviderOptions(ProviderOptions_ServerSideProvider.0 | ProviderOptions_UseComThreading.0);

#[allow(non_snake_case)]
impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(OPTIONS)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        none()
    }
    fn GetPropertyValue(&self, _: UIA_PROPERTY_ID) -> Result<VARIANT> {
        // Its title and the rest come from Windows.
        Ok(VARIANT::default())
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        unsafe { UiaHostProviderFromHwnd(self.hwnd) }
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let all = parts(self.hwnd);
        let part = match direction {
            NavigateDirection_FirstChild => all.first(),
            NavigateDirection_LastChild => all.last(),
            _ => None,
        };
        part.map_or_else(none, |p| Ok(Element { hwnd: self.hwnd, id: p.id }.into()))
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(UiaRect::default())
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root { hwnd: self.hwnd }.into())
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut at = POINT { x: x as i32, y: y as i32 };
        let k = unsafe {
            let _ = ScreenToClient(self.hwnd, &mut at);
            96.0 / GetDpiForWindow(self.hwnd).max(96) as f32
        };
        match parts(self.hwnd).iter().find(|p| p.rect.contains(at.x as f32 * k, at.y as f32 * k)) {
            Some(p) => Ok(Element { hwnd: self.hwnd, id: p.id }.into()),
            None => Ok(Root { hwnd: self.hwnd }.into()),
        }
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let row = parts(self.hwnd).into_iter().find(|p| p.current && p.kind != Kind::Tab);
        row.map_or_else(none, |p| Ok(Element { hwnd: self.hwnd, id: p.id }.into()))
    }
}

impl Element {
    fn part(&self) -> Result<Part> {
        parts(self.hwnd).into_iter().find(|p| p.id == self.id).map_or_else(gone, Ok)
    }

    fn press(&self) -> Result<()> {
        let (hwnd, part) = (self.hwnd, self.part()?);
        // Afterwards: what it opens may ask questions of its own.
        later(move || {
            app::try_with(|a| match part.hit {
                Hit::None => crate::popup::press(a, hwnd, part.id as usize - 1),
                hit => window::press(a, hwnd, hit),
            });
        });
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(OPTIONS)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let part = self.part()?;
        let fits = match pattern {
            UIA_InvokePatternId => part.kind != Kind::Text && part.checked.is_none(),
            UIA_TogglePatternId => part.checked.is_some(),
            UIA_SelectionItemPatternId => matches!(part.kind, Kind::Tab | Kind::Choice),
            _ => false,
        };
        if !fits {
            return none();
        }
        let me: IRawElementProviderSimple = Element { hwnd: self.hwnd, id: self.id }.into();
        me.cast()
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let part = self.part()?;
        let in_menu = matches!(part.kind, Kind::Item | Kind::Choice);
        Ok(match property {
            UIA_NamePropertyId => part.name.as_str().into(),
            UIA_ControlTypePropertyId => match part.kind {
                Kind::Button => UIA_ButtonControlTypeId,
                Kind::Tab => UIA_TabItemControlTypeId,
                Kind::Item => UIA_MenuItemControlTypeId,
                Kind::Choice => UIA_ListItemControlTypeId,
                Kind::Text => UIA_TextControlTypeId,
            }
            .0
            .into(),
            UIA_AutomationIdPropertyId => format!("{:?}", part.hit).as_str().into(),
            UIA_AcceleratorKeyPropertyId if !part.keys.is_empty() => part.keys.as_str().into(),
            UIA_IsEnabledPropertyId => part.enabled.into(),
            UIA_IsKeyboardFocusablePropertyId => in_menu.into(),
            UIA_HasKeyboardFocusPropertyId => (in_menu && part.current).into(),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

#[allow(non_snake_case)]
impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if direction == NavigateDirection_Parent {
            return Ok(Root { hwnd: self.hwnd }.into());
        }
        let all = parts(self.hwnd);
        let Some(at) = all.iter().position(|p| p.id == self.id) else { return gone() };
        let next = match direction {
            NavigateDirection_NextSibling => all.get(at + 1),
            NavigateDirection_PreviousSibling => at.checked_sub(1).and_then(|i| all.get(i)),
            _ => None,
        };
        next.map_or_else(none, |p| Ok(Element { hwnd: self.hwnd, id: p.id }.into()))
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        unsafe {
            let ids = SafeArrayCreateVector(VT_I4, 0, 2);
            for (i, id) in [UiaAppendRuntimeId as i32, self.id].iter().enumerate() {
                SafeArrayPutElement(ids, &(i as i32), id as *const i32 as *const _)?;
            }
            Ok(ids)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(on_screen(self.hwnd, self.part()?.rect))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Root { hwnd: self.hwnd }.into())
    }
}

#[allow(non_snake_case)]
impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        self.press()
    }
}

#[allow(non_snake_case)]
impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        self.press()
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(if self.part()?.checked == Some(true) { ToggleState_On } else { ToggleState_Off })
    }
}

#[allow(non_snake_case)]
impl ISelectionItemProvider_Impl for Element_Impl {
    fn Select(&self) -> Result<()> {
        self.press()
    }
    fn AddToSelection(&self) -> Result<()> {
        self.press()
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Ok(())
    }
    fn IsSelected(&self) -> Result<BOOL> {
        Ok(self.part()?.current.into())
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        Ok(Root { hwnd: self.hwnd }.into())
    }
}
