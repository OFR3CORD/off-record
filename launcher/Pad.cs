// Off Record launcher: a controller drives the window, as the in-game menu does. XInput is polled
// only while the launcher is the active window and the game is not running (the game has the pad
// then). D-pad or left stick up/down: the previous/next control; left/right: changes a choice (a
// list, a segmented choice, a switch) or moves sideways. A: presses or opens the control in focus.
// B: closes an open list, else goes back to Home. LB/RB: the previous/next page. The keyboard focus
// ring (Theme.xaml FocusRing) shows where the focus is, the same ring Tab shows.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Threading;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        [StructLayout(LayoutKind.Sequential)]
        struct XInputGamepad { public ushort Buttons; public byte LeftTrigger, RightTrigger; public short ThumbLX, ThumbLY, ThumbRX, ThumbRY; }
        [StructLayout(LayoutKind.Sequential)]
        struct XInputState { public uint Packet; public XInputGamepad Pad; }

        [DllImport("xinput1_4.dll", EntryPoint = "XInputGetState")]
        static extern uint XInputGetState14(uint user, out XInputState state);
        [DllImport("xinput9_1_0.dll", EntryPoint = "XInputGetState")]
        static extern uint XInputGetState910(uint user, out XInputState state);

        const ushort PadUp = 0x0001, PadDown = 0x0002, PadLeft = 0x0004, PadRight = 0x0008;
        const ushort PadLB = 0x0100, PadRB = 0x0200, PadA = 0x1000, PadB = 0x2000;
        const short StickDead = 16000;

        DispatcherTimer padTimer;
        bool padNoXInput, padOld;
        ushort padHeld;
        DateTime padRepeatAt;

        /// Starts polling the first connected controller (at start; quiet when there is none).
        void StartPad()
        {
            if (opts.Screenshot != null) return;
            padTimer = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(40) };
            padTimer.Tick += delegate { PollPad(); };
            padTimer.Start();
        }

        bool ReadPad(out XInputGamepad pad)
        {
            pad = default(XInputGamepad);
            if (padNoXInput) return false;
            for (uint user = 0; user < 4; user++)
            {
                XInputState s;
                uint r;
                try { r = padOld ? XInputGetState910(user, out s) : XInputGetState14(user, out s); }
                catch (DllNotFoundException) { if (padOld) { padNoXInput = true; return false; } padOld = true; return false; }
                catch (EntryPointNotFoundException) { padNoXInput = true; return false; }
                if (r == 0) { pad = s.Pad; return true; }
            }
            return false;
        }

        void PollPad()
        {
            if (!IsActive || gameRunning || launching) { padHeld = 0; return; }
            XInputGamepad pad;
            if (!ReadPad(out pad)) { padHeld = 0; return; }
            ushort b = pad.Buttons;
            // The left stick as the D-pad.
            if (pad.ThumbLY > StickDead) b |= PadUp;
            if (pad.ThumbLY < -StickDead) b |= PadDown;
            if (pad.ThumbLX < -StickDead) b |= PadLeft;
            if (pad.ThumbLX > StickDead) b |= PadRight;
            ushort pressed = (ushort)(b & ~padHeld);
            const ushort dirs = PadUp | PadDown | PadLeft | PadRight;
            // A held direction repeats: after 350 ms, then every 110 ms.
            if ((b & dirs) != 0 && (b & dirs) == (padHeld & dirs) && DateTime.UtcNow >= padRepeatAt)
            {
                pressed |= (ushort)(b & dirs);
                padRepeatAt = DateTime.UtcNow.AddMilliseconds(110);
            }
            else if ((pressed & dirs) != 0) padRepeatAt = DateTime.UtcNow.AddMilliseconds(350);
            padHeld = b;
            if (pressed == 0) return;
            if (!(Keyboard.FocusedElement is DependencyObject) || !IsKeyboardFocusWithin) { FocusFirst(); if ((pressed & (PadLB | PadRB)) == 0) return; }
            var el = Keyboard.FocusedElement as FrameworkElement;
            if ((pressed & PadUp) != 0) Move(FocusNavigationDirection.Previous);
            if ((pressed & PadDown) != 0) Move(FocusNavigationDirection.Next);
            if ((pressed & PadLeft) != 0) Side(el, -1);
            if ((pressed & PadRight) != 0) Side(el, +1);
            if ((pressed & PadA) != 0) Activate(el);
            if ((pressed & PadB) != 0) Back(el);
            if ((pressed & PadLB) != 0) StepPage(-1);
            if ((pressed & PadRB) != 0) StepPage(+1);
            ShowRing();
        }

        static System.Reflection.MethodInfo showFocusVisual;

        /// WPF draws the focus ring only after keyboard input: a pad press asks for it the way Tab does
        /// (KeyboardNavigation's own ShowFocusVisual). Best effort: without it the focus still moves.
        static void ShowRing()
        {
            try
            {
                if (showFocusVisual == null)
                    showFocusVisual = typeof(KeyboardNavigation).GetMethod("ShowFocusVisual", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static, null, Type.EmptyTypes, null);
                if (showFocusVisual != null) showFocusVisual.Invoke(null, null);
            }
            catch { }
        }

        void FocusFirst()
        {
            RadioButton nav;
            if (currentPage != null && navButtons.TryGetValue(currentPage, out nav)) { nav.Focus(); Keyboard.Focus(nav); }
            // The ring shows for keyboard focus moves; a programmatic first focus gets it by a Tab press's route.
            var top = Keyboard.FocusedElement as UIElement;
            if (top != null) top.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
        }

        static void Move(FocusNavigationDirection d)
        {
            var el = Keyboard.FocusedElement as UIElement;
            if (el == null) return;
            var item = el as ComboBoxItem;
            if (item != null)
            {
                // In an open list: up and down walk its items.
                el.MoveFocus(new TraversalRequest(d == FocusNavigationDirection.Previous ? FocusNavigationDirection.Up : FocusNavigationDirection.Down));
                return;
            }
            el.MoveFocus(new TraversalRequest(d));
        }

        static void Side(FrameworkElement el, int step)
        {
            var combo = el as ComboBox;
            if (combo != null && !combo.IsDropDownOpen && combo.Items.Count > 0)
            {
                combo.SelectedIndex = Math.Max(0, Math.Min(combo.Items.Count - 1, combo.SelectedIndex + step));
                return;
            }
            var sw = el as CheckBox;
            if (sw != null && sw.IsEnabled) { sw.IsChecked = step > 0; return; }
            var seg = el as RadioButton;
            if (seg != null && seg.GroupName != null && seg.Parent is Panel)
            {
                var group = ((Panel)seg.Parent).Children.OfType<RadioButton>().Where(r => r.IsEnabled).ToList();
                int i = group.IndexOf(seg) + step;
                if (i >= 0 && i < group.Count) { group[i].IsChecked = true; group[i].Focus(); }
                return;
            }
            if (el != null) el.MoveFocus(new TraversalRequest(step < 0 ? FocusNavigationDirection.Left : FocusNavigationDirection.Right));
        }

        static void Activate(FrameworkElement el)
        {
            if (el == null || !el.IsEnabled) return;
            var item = el as ComboBoxItem;
            if (item != null)
            {
                var owner = ItemsControl.ItemsControlFromItemContainer(item) as ComboBox;
                item.IsSelected = true;
                if (owner != null) { owner.IsDropDownOpen = false; owner.Focus(); }
                return;
            }
            var combo = el as ComboBox;
            if (combo != null) { combo.IsDropDownOpen = !combo.IsDropDownOpen; return; }
            var toggle = el as ToggleButton;
            if (toggle != null)
            {
                if (toggle is RadioButton) toggle.IsChecked = true; else toggle.IsChecked = toggle.IsChecked != true;
                return;
            }
            var button = el as Button;
            // As a click: the launcher's buttons act on Click.
            if (button != null) button.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent, button));
        }

        void Back(FrameworkElement el)
        {
            var item = el as ComboBoxItem;
            var owner = item != null ? ItemsControl.ItemsControlFromItemContainer(item) as ComboBox : el as ComboBox;
            if (owner != null && owner.IsDropDownOpen) { owner.IsDropDownOpen = false; owner.Focus(); return; }
            if (currentPage != "home") { SelectPage("home"); navButtons["home"].Focus(); }
        }

        void StepPage(int step)
        {
            var ids = Pages.Select(p => p[0]).Where(navButtons.ContainsKey).ToList();
            int i = Math.Max(0, ids.IndexOf(currentPage ?? "home")) + step;
            if (i < 0 || i >= ids.Count) return;
            SelectPage(ids[i]);
            navButtons[ids[i]].Focus();
        }
    }
}
