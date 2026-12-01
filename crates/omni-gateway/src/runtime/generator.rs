//! `generate`: a [`Stream`] written as one async body that hands its items
//! out with `y.emit(item).await`. The request path's long streams (dispatch,
//! screening, the SSE body) are loops with several exits; this keeps them
//! written as loops, without a macro and without `unsafe`.
//!
//! The contract, which the callers' invariants rest on:
//!
//! - **Lazy.** Building the stream runs nothing: the body first runs inside
//!   the first `poll_next`.
//! - **No read-ahead.** `emit` suspends the body, and the item goes out from
//!   that same `poll_next`; the body resumes only when the consumer polls
//!   again. One item per poll, in emit order.
//! - **Cancellation is drop.** Dropping the stream drops the body where it is
//!   suspended, with every value it holds. Nothing else owns them.
//! - **Ends once.** When the body returns, the stream ends; every later poll
//!   is `None` without touching the body.
//! - **Its own body only.** A [`Yielder`] emits only inside its generator's
//!   body: an `emit` awaited outside any generator's poll, or by another
//!   generator's body, panics instead of handing its item elsewhere.
//!
//! How an item travels: each item type has one slot per thread (see
//! [`Slot`]). `emit` moves the item in and suspends; the `poll_next`
//! polling the body moves it out before returning, so no item stays in a
//! slot across polls. A `poll_next` that finds the slot full (an enclosing
//! poll's item, only when a body emits and polls a generator of the same
//! type at once) sets it aside while it polls and puts it back after, so
//! nested generators never see each other's items. A body that panics
//! drops the item it left there as the panic leaves `poll_next`.
//!
//! Which generator is polling: each has a process-unique id, its yielder
//! carries it, and `poll_next` marks it the thread's active one for the
//! type (restoring the enclosing one after). `emit` compares the two.
//!
//! Per item: `emit` swaps the item from its future into the empty slot
//! (inlined vector moves, no `memcpy` call) and `poll_next` moves it from the
//! slot straight into its result (one `memcpy` call), where `async-stream`
//! makes three calls between the same two points; a few thread-local flag
//! checks and one integer compare; no lock, no allocation. The common poll
//! builds nothing item-sized ([`Turn`] is an id); the set-aside path is out
//! of line.
//!
//! Judge a change here by the whole gateway's CPU on long streams
//! (`many-chunks`, the `chunks-2000` matrix cases), and read the emitted
//! code: a microbenchmark misleads. This module's first version beat
//! `async-stream` in one (four nested layers, ~22-25 ns against ~30-33 per
//! item per layer) yet cost the gateway 4-7% more CPU than `async-stream`
//! on `many-chunks` and the `chunks-2000` cases: in the real dispatch body
//! every event (160 bytes) went through six `memcpy` calls (one into its
//! emit future, two inside an out-of-line `Emit::poll`, three in
//! `poll_next`, one of which copied the set-aside field of the poll guard on
//! every poll so the guard's out-of-line drop could read it), and the slot's
//! thread-exit destructor was checked on every access. Designs measured
//! slower and dropped: a `Mutex` slot shared with the body (~20 ns more than
//! `async-stream` per item), and a `Cell` slot saved and restored with
//! `take`/`set` on every poll (the extra moves of a large item, ~6% more
//! gateway CPU per 2000-chunk stream).

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::thread::LocalKey;

use futures_util::Stream;
use futures_util::stream::FusedStream;

/// An item type a generator can emit: it names its per-thread slot.
/// Implemented with `yielded!` for each type the gateway streams. A slot is
/// only ever borrowed inside one of this module's calls, never across one.
pub trait Yielded: Sized + 'static {
    /// This thread's slot for the type.
    fn slot() -> &'static LocalKey<Slot<Self>>;
}

/// One thread's slot for an item type: the item in flight, and which
/// generator of the type this thread is polling (`0`: none).
///
/// The item cell is never dropped: it holds an item only inside one
/// `poll_next` (which always empties it before returning, on unwind too), so
/// it is empty whenever its thread could exit. Without drop glue the slot
/// needs no thread-exit destructor, and so no "registered yet?" check on
/// every access.
pub struct Slot<T> {
    active: Cell<u64>,
    item: ManuallyDrop<RefCell<Option<T>>>,
}

impl<T> Slot<T> {
    /// An empty slot, no generator active.
    pub const fn new() -> Self {
        Self {
            active: Cell::new(0),
            item: ManuallyDrop::new(RefCell::new(None)),
        }
    }
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self::new()
    }
}

macro_rules! yielded {
    ($($item:ty),* $(,)?) => {$(
        impl Yielded for $item {
            fn slot() -> &'static LocalKey<Slot<Self>> {
                thread_local!(static SLOT: Slot<$item> = const { Slot::new() });
                &SLOT
            }
        }
    )*};
}

yielded!(
    Result<omni_ir::stream::StreamEvent, omni_ir::error::GatewayError>,
    Result<hyper::body::Frame<bytes::Bytes>, std::io::Error>,
);

/// Generator ids: unique per process, never `0` (the "none active" mark).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Hands items to the stream. Only meaningful inside the body it was given
/// to: an `emit` awaited anywhere else (outside any generator's poll, or in
/// the body of another generator, nested or not) panics.
pub struct Yielder<T> {
    id: u64,
    item: PhantomData<fn(T)>,
}

impl<T: Yielded> Yielder<T> {
    /// Suspends the body until the consumer has taken `item` and polls again.
    pub fn emit(&self, item: T) -> Emit<T> {
        Emit {
            id: self.id,
            item: Some(item),
        }
    }
}

/// The future [`Yielder::emit`] returns.
#[must_use = "an item goes out only when its emit is awaited"]
pub struct Emit<T> {
    id: u64,
    item: Option<T>,
}

// The item is moved, never pinned.
impl<T> Unpin for Emit<T> {}

#[cold]
#[inline(never)]
fn misused(active: u64) -> ! {
    if active == 0 {
        panic!("generator: an emit was awaited outside any generator's poll");
    }
    panic!("generator: an emit was awaited inside another generator's body");
}

impl<T: Yielded> Future for Emit<T> {
    type Output = ();

    #[inline]
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.item.is_none() {
            // Taken on an earlier poll: the consumer has it.
            return Poll::Ready(());
        }
        T::slot().with(|slot| {
            let active = slot.active.get();
            if active != this.id {
                misused(active);
            }
            let mut held = slot.item.borrow_mut();
            // Full only for a second emit in the same poll (a body that
            // awaits two at once): this one stays and goes out on the next
            // poll. Empty: the item moves straight from this future into the
            // slot (a swap with the empty slot, inlined: no intermediate copy,
            // no `memcpy` call).
            if held.is_none() {
                std::mem::swap(&mut *held, &mut this.item);
            }
        });
        // No wake: the `poll_next` polling this body returns the item, and
        // the consumer's next poll resumes it.
        Poll::Pending
    }
}

pin_project_lite::pin_project! {
    /// The stream [`generate`] returns.
    #[must_use = "streams do nothing unless polled"]
    pub struct Generator<T, F> {
        id: u64,
        done: bool,
        item: PhantomData<fn() -> T>,
        #[pin]
        body: F,
    }
}

/// A stream of what `body` emits. `body` is called here, so it should be
/// `|y| async move { … }`: the async block it returns is what runs, on the
/// first poll.
pub fn generate<T, F, B>(body: B) -> Generator<T, F>
where
    T: Yielded,
    F: Future<Output = ()>,
    B: FnOnce(Yielder<T>) -> F,
{
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    Generator {
        id,
        done: false,
        item: PhantomData,
        body: body(Yielder {
            id,
            item: PhantomData,
        }),
    }
}

/// One `poll_next` of a generator that found the slot empty (every poll but
/// the nested case below): [`Turn::begin`] marks it the thread's active
/// generator of `T`, [`Turn::end`] makes the enclosing one active again and
/// takes the item. Only an id wide, so a poll copies nothing the size of an
/// item for it. Its drop runs only when the body's poll unwinds (`end`
/// forgets it): it restores the enclosing generator and drops whatever this
/// poll left in the slot.
struct Turn<T: Yielded> {
    outer_id: u64,
    item: PhantomData<fn() -> T>,
}

impl<T: Yielded> Turn<T> {
    /// `None` when the slot is full (an enclosing poll's item is in it):
    /// that poll goes through [`poll_beside`].
    #[inline]
    fn begin(id: u64) -> Option<Self> {
        T::slot().with(|slot| {
            if slot.item.borrow().is_some() {
                return None;
            }
            Some(Self {
                outer_id: slot.active.replace(id),
                item: PhantomData,
            })
        })
    }

    /// The item this poll emitted, if any; the enclosing generator is the
    /// active one again.
    #[inline]
    fn end(self) -> Option<T> {
        let outer_id = self.outer_id;
        std::mem::forget(self);
        leave::<T>(outer_id)
    }
}

impl<T: Yielded> Drop for Turn<T> {
    fn drop(&mut self) {
        // Outside the slot's borrow: an item's own drop may poll.
        drop(leave::<T>(self.outer_id));
    }
}

/// Makes `outer_id` the thread's active generator of `T` again and takes
/// what is in the slot.
#[inline]
fn leave<T: Yielded>(outer_id: u64) -> Option<T> {
    T::slot().with(|slot| {
        slot.active.set(outer_id);
        slot.item.borrow_mut().take()
    })
}

/// A `poll_next` that found the slot full: an enclosing poll's item, only
/// when a body emits and, in the same poll, polls a generator of the same
/// type. That item is set aside while this generator polls and put back
/// after, so nested generators never see each other's items.
#[cold]
#[inline(never)]
fn poll_beside<T: Yielded, F: Future<Output = ()>>(
    id: u64,
    done: &mut bool,
    body: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> Poll<Option<T>> {
    #[cfg(test)]
    tests::BESIDE.with(|n| n.set(n.get() + 1));
    let enter = Enter::<T>::new(id);
    let finished = body.poll(cx).is_ready();
    let item = enter.take();
    drop(enter);
    *done = finished;
    if item.is_none() && !finished {
        return Poll::Pending;
    }
    Poll::Ready(item)
}

/// [`poll_beside`]'s poll: marks the generator the thread's active one of
/// `T` and sets the slot's content (the enclosing poll's item) aside. The
/// poll's [`Enter::take`] restores the enclosing generator; dropping puts the
/// set-aside item back, on unwind as well (then restoring the enclosing
/// generator too, and dropping whatever this poll left in the slot).
struct Enter<T: Yielded> {
    outer_id: u64,
    outer: Option<T>,
}

impl<T: Yielded> Enter<T> {
    #[inline]
    fn new(id: u64) -> Self {
        T::slot().with(|slot| Self {
            outer_id: slot.active.replace(id),
            outer: slot.item.borrow_mut().take(),
        })
    }

    /// The item this poll emitted, if any; the enclosing generator is the
    /// active one again.
    #[inline]
    fn take(&self) -> Option<T> {
        leave::<T>(self.outer_id)
    }
}

impl<T: Yielded> Drop for Enter<T> {
    fn drop(&mut self) {
        // After `take`, the slot is empty and nothing is left over; on
        // unwind, what this poll left there comes back and is dropped.
        let outer = self.outer.take();
        let left = T::slot().with(|slot| {
            slot.active.set(self.outer_id);
            std::mem::replace(&mut *slot.item.borrow_mut(), outer)
        });
        // Outside the slot's borrow: an item's own drop may poll.
        drop(left);
    }
}

impl<T: Yielded, F: Future<Output = ()>> Stream for Generator<T, F> {
    type Item = T;

    #[inline]
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let me = self.project();
        if *me.done {
            return Poll::Ready(None);
        }
        let Some(turn) = Turn::<T>::begin(*me.id) else {
            return poll_beside(*me.id, me.done, me.body, cx);
        };
        let finished = me.body.poll(cx).is_ready();
        *me.done = finished;
        // For the gateway's item types `Ready(Some(item))` has the item's own
        // layout: one copy, straight from the slot into the result.
        let item = turn.end();
        if item.is_none() && !finished {
            return Poll::Pending;
        }
        Poll::Ready(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done { (0, Some(0)) } else { (0, None) }
    }
}

impl<T: Yielded, F: Future<Output = ()>> FusedStream for Generator<T, F> {
    fn is_terminated(&self) -> bool {
        self.done
    }
}

#[cfg(test)]
yielded!(u32, (u32, u32), tests::Counted);

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use futures_util::StreamExt as _;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    thread_local! {
        /// Polls this thread sent through [`poll_beside`], the set-aside
        /// path whose guard holds an item: only a slot full on entry may
        /// take it.
        pub(super) static BESIDE: Cell<u32> = const { Cell::new(0) };
    }

    /// How many polls on this thread took the set-aside path while `f` ran.
    fn beside_polls(f: impl FnOnce()) -> u32 {
        let before = BESIDE.with(Cell::get);
        f();
        BESIDE.with(Cell::get) - before
    }

    fn poll<S: Stream + Unpin>(s: &mut S) -> Poll<Option<S::Item>> {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        s.poll_next_unpin(&mut cx)
    }

    /// Counts how far the body got, and records when what it holds drops.
    struct Held(Arc<Mutex<Vec<&'static str>>>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("dropped");
        }
    }

    #[test]
    fn the_common_poll_path_carries_nothing_item_sized() {
        // What made the first version cost the gateway CPU per item: a slot
        // with drop glue gets a thread-exit destructor whose registration is
        // checked on every access, and a poll guard holding an item gets
        // that field copied on every poll.
        type Event = Result<omni_ir::stream::StreamEvent, omni_ir::error::GatewayError>;
        type Frames = Result<hyper::body::Frame<bytes::Bytes>, std::io::Error>;
        assert!(!std::mem::needs_drop::<Slot<Event>>());
        assert!(!std::mem::needs_drop::<Slot<Frames>>());
        assert_eq!(size_of::<Turn<Event>>(), size_of::<u64>());
        assert_eq!(size_of::<Turn<Frames>>(), size_of::<u64>());
    }

    #[test]
    fn nothing_runs_before_the_first_poll_and_each_poll_resumes_one_step() {
        let steps = Arc::new(AtomicU32::new(0));
        let seen = steps.clone();
        let mut s = Box::pin(generate(move |y| async move {
            for i in 1..=3u32 {
                seen.fetch_add(1, Ordering::SeqCst);
                y.emit(i).await;
            }
            seen.fetch_add(10, Ordering::SeqCst);
        }));
        assert_eq!(steps.load(Ordering::SeqCst), 0, "lazy");
        assert_eq!(s.size_hint(), (0, None));
        let beside = beside_polls(|| {
            for i in 1..=3u32 {
                assert_eq!(poll(&mut s), Poll::Ready(Some(i)));
                // The body is parked at the emit that produced `i`: no read-ahead.
                assert_eq!(steps.load(Ordering::SeqCst), i);
            }
            assert_eq!(poll(&mut s), Poll::Ready(None));
        });
        // An empty slot on entry: every poll took the common path.
        assert_eq!(
            beside, 0,
            "a poll with an empty slot took the set-aside path"
        );
        assert_eq!(steps.load(Ordering::SeqCst), 13);
        assert!(s.is_terminated());
        assert_eq!(s.size_hint(), (0, Some(0)));
        // Ended: later polls are `None` and never resume the body.
        assert_eq!(poll(&mut s), Poll::Ready(None));
        assert_eq!(steps.load(Ordering::SeqCst), 13);
    }

    #[test]
    fn dropping_the_stream_drops_the_suspended_body_and_what_it_holds() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let held = Held(log.clone());
        let after = log.clone();
        let mut s = Box::pin(generate(move |y| async move {
            let _held = held;
            y.emit(1u32).await;
            after.lock().unwrap().push("resumed");
            y.emit(2u32).await;
        }));
        assert_eq!(poll(&mut s), Poll::Ready(Some(1)));
        assert!(log.lock().unwrap().is_empty());
        drop(s);
        assert_eq!(*log.lock().unwrap(), ["dropped"]);
    }

    #[test]
    fn an_unpolled_stream_drops_its_captures_without_running() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let held = Held(log.clone());
        let ran = log.clone();
        let s = generate(move |y: Yielder<u32>| async move {
            let _held = held;
            ran.lock().unwrap().push("ran");
            y.emit(1).await;
        });
        drop(s);
        assert_eq!(*log.lock().unwrap(), ["dropped"]);
    }

    #[test]
    fn a_pending_await_in_the_body_is_pending_and_resumes_there() {
        let (tx, rx) = tokio::sync::oneshot::channel::<u32>();
        let mut s = Box::pin(generate(move |y| async move {
            y.emit(1u32).await;
            let v = rx.await.unwrap();
            y.emit(v).await;
        }));
        assert_eq!(poll(&mut s), Poll::Ready(Some(1)));
        assert_eq!(poll(&mut s), Poll::Pending);
        assert_eq!(poll(&mut s), Poll::Pending);
        tx.send(7).unwrap();
        assert_eq!(poll(&mut s), Poll::Ready(Some(7)));
        assert_eq!(poll(&mut s), Poll::Ready(None));
    }

    #[test]
    fn nested_generators_of_one_type_keep_their_own_items() {
        let inner = Box::pin(generate(|y| async move {
            for i in [10u32, 20, 30] {
                y.emit(i).await;
            }
        }));
        let mut outer = Box::pin(generate(move |y| async move {
            let mut inner = inner;
            y.emit(1u32).await;
            while let Some(i) = inner.next().await {
                y.emit(i + 1).await;
            }
            y.emit(2).await;
        }));
        let mut out = Vec::new();
        let beside = beside_polls(|| {
            while let Poll::Ready(Some(i)) = poll(&mut outer) {
                out.push(i);
            }
        });
        assert_eq!(out, [1, 11, 21, 31, 2]);
        // Nested, but the outer item has always gone out before the inner
        // poll: the slot is empty, so the common path.
        assert_eq!(
            beside, 0,
            "a poll with an empty slot took the set-aside path"
        );
    }

    #[test]
    fn an_enclosing_polls_pending_item_survives_an_inner_poll() {
        // The outer body emits and, in the same poll, polls an inner
        // generator of the same type: each keeps its own item.
        let mut inner = Box::pin(generate(|y| async move {
            y.emit(99u32).await;
        }));
        let mut outer = Box::pin(generate(move |y| async move {
            let both = futures_util::future::join(y.emit(1u32), inner.next());
            let ((), got) = both.await;
            y.emit(got.unwrap() + 1000).await;
        }));
        let beside = beside_polls(|| {
            assert_eq!(poll(&mut outer), Poll::Ready(Some(1)));
            assert_eq!(poll(&mut outer), Poll::Ready(Some(1099)));
            assert_eq!(poll(&mut outer), Poll::Ready(None));
        });
        // Only the inner poll that found the outer item in the slot.
        assert_eq!(beside, 1);
    }

    #[test]
    fn two_emits_in_one_poll_go_out_one_per_poll_in_order() {
        let mut s = Box::pin(generate(|y| async move {
            let ((), ()) = futures_util::future::join(y.emit((1u32, 0u32)), y.emit((2, 0))).await;
        }));
        assert_eq!(poll(&mut s), Poll::Ready(Some((1, 0))));
        assert_eq!(poll(&mut s), Poll::Ready(Some((2, 0))));
        assert_eq!(poll(&mut s), Poll::Ready(None));
    }

    #[test]
    #[should_panic(expected = "generator: an emit was awaited inside another generator's body")]
    fn an_inner_body_awaiting_the_outer_yielders_emit_panics() {
        let mut outer = Box::pin(generate(|y: Yielder<u32>| async move {
            let y = &y;
            // The inner body awaits the outer's emit, not its own.
            let mut inner = Box::pin(generate(move |_own: Yielder<u32>| async move {
                y.emit(5).await;
            }));
            let got = inner.next().await;
            y.emit(got.map_or(0, |i| i + 100)).await;
        }));
        let _unreached = poll(&mut outer);
    }

    #[test]
    #[should_panic(expected = "generator: an emit was awaited outside any generator's poll")]
    fn a_yielder_polled_outside_its_generator_panics() {
        let mut stolen = None;
        let s = generate(|y: Yielder<u32>| {
            stolen = Some(y);
            async {}
        });
        drop(s);
        let y = stolen.unwrap();
        let mut emit = y.emit(1);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let _unreached = Pin::new(&mut emit).poll(&mut cx);
    }

    #[test]
    fn a_yielder_moved_into_an_unrelated_generator_panics_there() {
        let mut stolen = None;
        let _owner = generate(|y: Yielder<u32>| {
            stolen = Some(y);
            async {}
        });
        let y = stolen.unwrap();
        let mut other = Box::pin(generate(move |_own: Yielder<u32>| async move {
            y.emit(1).await;
        }));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| poll(&mut other)));
        assert!(caught.is_err(), "a foreign yielder's emit went through");
        // The thread's slot is left clean: a fresh generator works.
        let mut fresh = Box::pin(generate(|y| async move { y.emit(9u32).await }));
        assert_eq!(poll(&mut fresh), Poll::Ready(Some(9)));
    }

    /// An item that counts its drops.
    pub(super) struct Counted(pub(super) Arc<AtomicU32>);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_body_that_panics_after_an_emit_drops_that_item_as_the_panic_leaves() {
        let drops = Arc::new(AtomicU32::new(0));
        let item = Counted(drops.clone());
        let mut s = Box::pin(generate(move |y| async move {
            // The emit stores its item, then the same poll panics.
            let ((), ()) = futures_util::future::join(y.emit(item), async {
                panic!("body panics");
            })
            .await;
        }));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _unreached = poll(&mut s);
        }));
        assert!(caught.is_err());
        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "the emitted item stayed in the thread's slot past the panic"
        );
        // Nothing stale is handed to the next generator of the type.
        let next = Arc::new(AtomicU32::new(0));
        let fresh_item = Counted(next.clone());
        let mut fresh = Box::pin(generate(move |y| async move { y.emit(fresh_item).await }));
        let Poll::Ready(Some(got)) = poll(&mut fresh) else {
            panic!("no item");
        };
        assert!(Arc::ptr_eq(&got.0, &next), "a stale item came out");
        drop(got);
        drop(s);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_inner_panic_caught_by_the_outer_body_leaves_the_outer_whole() {
        let drops = Arc::new(AtomicU32::new(0));
        let inner_item = Counted(drops.clone());
        let mut inner = Box::pin(generate(move |y| async move {
            let ((), ()) = futures_util::future::join(y.emit(inner_item), async {
                panic!("inner panics");
            })
            .await;
        }));
        let seen = drops.clone();
        let outer_drops = Arc::new(AtomicU32::new(0));
        let outer_item = Counted(outer_drops.clone());
        let mut outer = Box::pin(generate(move |y| async move {
            let caught =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| poll(&mut inner)));
            assert!(caught.is_err());
            assert_eq!(
                seen.load(Ordering::SeqCst),
                1,
                "inner item outlived the panic"
            );
            // The outer generator is the active one again.
            y.emit(outer_item).await;
        }));
        let Poll::Ready(Some(got)) = poll(&mut outer) else {
            panic!("no item");
        };
        assert!(Arc::ptr_eq(&got.0, &outer_drops));
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_inner_panic_beside_a_pending_outer_item_keeps_the_outer_item_and_generator() {
        // The outer body emits, polls an inner generator that emits and
        // panics (caught), and emits again, all in one poll.
        let drops = Arc::new(AtomicU32::new(0));
        let inner_item = Counted(drops.clone());
        let mut inner = Box::pin(generate(move |y| async move {
            let ((), ()) = futures_util::future::join(y.emit(inner_item), async {
                panic!("inner panics");
            })
            .await;
        }));
        let (a, b) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (item_a, item_b) = (Counted(a.clone()), Counted(b.clone()));
        let seen = drops.clone();
        let mut outer = Box::pin(generate(move |y| async move {
            let caught = async {
                let caught =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| poll(&mut inner)));
                assert!(caught.is_err());
                assert_eq!(
                    seen.load(Ordering::SeqCst),
                    1,
                    "inner item outlived the panic"
                );
            };
            let ((), (), ()) =
                futures_util::future::join3(y.emit(item_a), caught, y.emit(item_b)).await;
        }));
        let out: Vec<_> = std::iter::from_fn(|| match poll(&mut outer) {
            Poll::Ready(Some(item)) => Some(item),
            _ => None,
        })
        .collect();
        assert_eq!(out.len(), 2);
        assert!(Arc::ptr_eq(&out[0].0, &a));
        assert!(Arc::ptr_eq(&out[1].0, &b));
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }
}
