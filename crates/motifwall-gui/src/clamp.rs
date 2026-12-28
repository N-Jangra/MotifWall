//! Keeps a page at a readable width, centred in a wider window.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct Clamp {
        pub max: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "MotifClamp";
        type Type = super::Clamp;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Clamp {}

    impl Clamp {
        /// The child's width inside a box that is `room` wide.
        fn width(&self, child: &gtk::Widget, room: i32) -> i32 {
            room.min(self.max.get()).max(child.measure(gtk::Orientation::Horizontal, -1).0)
        }
    }

    impl LayoutManagerImpl for Clamp {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else { return (0, 0, -1, -1) };
            if orientation == gtk::Orientation::Horizontal {
                let (min, natural, ..) = child.measure(orientation, -1);
                return (min, natural.min(self.max.get()).max(min), -1, -1);
            }
            let width = if for_size < 0 { -1 } else { self.width(&child, for_size) };
            let (min, natural, ..) = child.measure(orientation, width);
            (min, natural, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            let Some(child) = widget.first_child() else { return };
            let wide = self.width(&child, width);
            child.size_allocate(&gtk::Allocation::new((width - wide) / 2, 0, wide, height), baseline);
        }
    }
}

glib::wrapper! {
    pub struct Clamp(ObjectSubclass<imp::Clamp>) @extends gtk::LayoutManager;
}

/// `child` in a box that never lets it grow wider than `max`.
pub fn clamp(child: &impl IsA<gtk::Widget>, max: i32) -> gtk::Box {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let layout: Clamp = glib::Object::new();
    layout.imp().max.set(max);
    holder.set_layout_manager(Some(layout));
    holder.append(child);
    holder
}
