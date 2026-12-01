//! 可观测的内存限额分配器。
//!
//! QuickJS 内置的 `JS_SetMemoryLimit` 在触发 OOM 时，异常对象本身也可能分配失败，
//! rquickjs 最终只看到一个 null 异常值，宿主无法区分「内存超限」与「脚本抛了 null」。
//! 这里改为注入自定义 allocator：分配前累计用量，超限即返回空指针并置位
//! `exceeded` 标志，宿主据此稳定地把错误归类为 [`PluginErrorKind::MemoryLimit`]。

use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use rquickjs::allocator::{Allocator, RustAllocator};

/// 插件线程内共享的内存预算状态。
pub(crate) struct MemoryBudget {
    limit: usize,
    exceeded: Rc<Cell<bool>>,
}

impl MemoryBudget {
    /// `limit == 0` 表示不限制（与 QuickJS 的语义一致）。
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            exceeded: Rc::new(Cell::new(false)),
        }
    }

    pub(crate) fn allocator(&self) -> LimitedAllocator {
        LimitedAllocator {
            inner: RustAllocator,
            used: 0,
            limit: self.limit,
            exceeded: self.exceeded.clone(),
        }
    }

    pub(crate) fn reset_exceeded(&self) {
        self.exceeded.set(false);
    }

    pub(crate) fn exceeded(&self) -> bool {
        self.exceeded.get()
    }
}

/// 包装 rquickjs 的 `RustAllocator`，按字节数设限并记录是否拒绝过分配。
pub(crate) struct LimitedAllocator {
    inner: RustAllocator,
    used: usize,
    limit: usize,
    exceeded: Rc<Cell<bool>>,
}

impl LimitedAllocator {
    fn within_budget(&mut self, base: usize, additional: usize) -> bool {
        if self.limit == 0 {
            return true;
        }
        if base.saturating_add(additional) > self.limit {
            self.exceeded.set(true);
            false
        } else {
            true
        }
    }
}

unsafe impl Allocator for LimitedAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.within_budget(self.used, size) {
            return ptr::null_mut();
        }
        let ptr = self.inner.alloc(size);
        if !ptr.is_null() {
            self.used += unsafe { RustAllocator::usable_size(ptr) };
        }
        ptr
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else {
            self.exceeded.set(true);
            return ptr::null_mut();
        };
        if !self.within_budget(self.used, total) {
            return ptr::null_mut();
        }
        let ptr = self.inner.calloc(count, size);
        if !ptr.is_null() {
            self.used += unsafe { RustAllocator::usable_size(ptr) };
        }
        ptr
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        if ptr.is_null() {
            return;
        }
        let size = RustAllocator::usable_size(ptr);
        self.used = self.used.saturating_sub(size);
        unsafe { self.inner.dealloc(ptr) }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        let previous = if ptr.is_null() {
            0
        } else {
            RustAllocator::usable_size(ptr)
        };
        let base = self.used.saturating_sub(previous);
        if !self.within_budget(base, new_size) {
            return ptr::null_mut();
        }
        let new_ptr = unsafe { self.inner.realloc(ptr, new_size) };
        if !new_ptr.is_null() {
            self.used = base + RustAllocator::usable_size(new_ptr);
        }
        new_ptr
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize
    where
        Self: Sized,
    {
        RustAllocator::usable_size(ptr)
    }
}
