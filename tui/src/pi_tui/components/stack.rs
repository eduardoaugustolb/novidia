//! Port de `components/stack.ts` (tipos + normalização) e base de v/h-stack.

use crate::pi_tui::layout::{allocate_stack_sizes, StackEntryInfo};
use crate::pi_tui::tui::Component;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Basis {
    Auto,
    Size(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAlign {
    Stretch,
    Start,
    Center,
    End,
}

pub struct StackEntryOptions {
    pub basis: Basis,
    pub grow: f64,
    pub shrink: f64,
    pub min_size: usize,
    pub max_size: usize,
    pub visible: Option<Rc<dyn Fn(usize, usize) -> bool>>,
}

impl Default for StackEntryOptions {
    fn default() -> Self {
        Self {
            basis: Basis::Auto,
            grow: 0.0,
            shrink: 1.0,
            min_size: 0,
            max_size: usize::MAX,
            visible: None,
        }
    }
}

pub struct StackEntry {
    pub component: Box<dyn Component>,
    pub basis: Option<usize>,
    pub grow: f64,
    pub shrink: f64,
    pub min_size: usize,
    pub max_size: usize,
    pub visible: Option<Rc<dyn Fn(usize, usize) -> bool>>,
}

fn norm_size(v: f64, fallback: usize) -> usize {
    if !v.is_finite() {
        return fallback;
    }
    (v.floor() as i64).max(0) as usize
}

fn norm_weight(v: f64, fallback: f64) -> f64 {
    if !v.is_finite() || v < 0.0 {
        fallback
    } else {
        v
    }
}

impl StackEntry {
    pub fn new(component: Box<dyn Component>, options: StackEntryOptions) -> Self {
        let basis = match options.basis {
            Basis::Auto => None,
            Basis::Size(v) => {
                if v.is_finite() {
                    Some(norm_size(v, 0))
                } else {
                    None
                }
            }
        };
        Self {
            component,
            basis,
            grow: norm_weight(options.grow, 0.0),
            shrink: norm_weight(options.shrink, 1.0),
            min_size: options.min_size,
            max_size: options.max_size,
            visible: options.visible,
        }
    }

    pub fn plain(component: Box<dyn Component>) -> Self {
        Self::new(component, StackEntryOptions::default())
    }

    pub fn is_visible(&self, viewport_width: usize, viewport_height: usize) -> bool {
        match &self.visible {
            Some(f) => f(viewport_width, viewport_height),
            None => true,
        }
    }

    pub fn info(&self, intrinsic: usize) -> StackEntryInfo {
        StackEntryInfo {
            basis: self.basis,
            grow: self.grow,
            shrink: self.shrink,
            min_size: self.min_size,
            max_size: self.max_size,
            intrinsic,
        }
    }
}

/// Intrínsecos por entrada (Some) ou None quando invisível.
pub fn intrinsic_heights(
    entries: &mut [StackEntry],
    width: usize,
    viewport_height: usize,
) -> Vec<Option<usize>> {
    entries
        .iter_mut()
        .map(|e| {
            if e.is_visible(width, viewport_height) {
                Some(e.component.intrinsic_height(width))
            } else {
                None
            }
        })
        .collect()
}

pub fn stack_infos(
    entries: &[StackEntry],
    intrinsics: &[Option<usize>],
) -> (Vec<usize>, Vec<StackEntryInfo>) {
    let mut visible_idx = Vec::new();
    let mut infos = Vec::new();
    for (i, (entry, intrinsic)) in entries.iter().zip(intrinsics.iter()).enumerate() {
        if let Some(v) = intrinsic {
            visible_idx.push(i);
            infos.push(entry.info(*v));
        }
    }
    (visible_idx, infos)
}

pub fn allocate_for_entries(
    infos: &[StackEntryInfo],
    available: Option<usize>,
    gap: usize,
) -> Vec<usize> {
    allocate_stack_sizes(infos, available, gap)
}

#[derive(Debug, Clone, Copy)]
pub struct StackOptions {
    pub gap: usize,
    pub align: StackAlign,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            gap: 0,
            align: StackAlign::Stretch,
        }
    }
}
