---
category: contributing
slug: contributing/rust
title: Primer on Rust
description: Learn the basics of Rust programming language in the context of Yarn development.
sidebar:
  order: 4
---

Rust is a modern programming language designed for performance and safety. We'll cover here the basics when coming from a TypeScript background. Some things are very similar, some others are worth longer explanations.

## General differences

- Variables can be freely redefined. You can have multiple statements in a row doing `let foo = ...;`:

```rs
let foo = 1;
let foo = String::from("bar");
```

- Their _content_, however, is immutable by default. The declaration must be annotated with `mut` to allow mutating the object stored in the variable:

```rs
let mut items = Vec::new();
items.push("foo");
```

- Rust uses iterators _a lot_. It's a powerful tool for processing collections of data efficiently, and thanks to the trait system, you can add new methods to existing iterators:

```rs
items.iter()
  .filter(|item| !item.starts_with("_"))
  .map(|item| item.to_uppercase())
  .collect::<Vec<_>>();
```

## Error handling

Rather than throwing exceptions, Rust uses a `Result<T, E>` type to handle errors. This generic type accepts two parameters: `T` represents the type of the successful result, and `E` represents the type of the error.

The trick is the `?` operator. Usable in functions that return a `Result` or `Option`, it propagates errors or `None` up the call stack without boilerplate.

In the example below, if `input.parse()` returns an `Err(...)`, `parse_number` immediately stops and returns that `Err`:

```rs
fn parse_number(input: &str) -> Result<i32, ParseIntError> {
    let number = input.parse()?;
    Ok(number)
}
```

## Async / await

Rust uses syntax similar to JavaScript's `async`/`await`:

```rs
async fn my_task() {
  do_something().await;
}
```

Instead of promises, Rust uses `Future`s. Unlike promises, futures **only run when awaited**. Another difference is that a future's type encodes not only its output, but also the specific function that produced it.

In the following example, even though both functions return `()`, their futures have different concrete types:

```rs
async fn do_something_1() {}
async fn do_something_2() {}

fn main() {
  let mut items = vec![];
  // error[E0308]: mismatched types
  items.push(do_something_1());
  items.push(do_something_2());
}
```

To store them in the same collection, box them as `BoxFuture`:

```rs
use futures::future::BoxFuture;

async fn do_something_1() {}
async fn do_something_2() {}

fn main() {
  let mut items: Vec<BoxFuture<'_, ()>> = vec![];
  items.push(Box::pin(do_something_1()));
  items.push(Box::pin(do_something_2()));
}
```

However the borrow checker is very careful with lifetimes; passing references to async functions can be tricky when the compiler cannot prove that the references will be valid for the duration of the async function execution:

```rs
async fn do_something(val: &i32) {
  // ...
}

async fn multiple_things_in_parallel() {
  let mut futures = Vec::new();
  for i in 0..10 {
    // error[E0597]: `i` does not live long enough
    futures.push(do_something(&i));
  }
}
```

In the example above we pass a reference to the memory where `i` is stored; the compiler is smart enough to understand that this memory space will be rewritten after each `for` iteration, so it refuses to pass it to `do_something` (note that we're not calling `await`, so unlike JavaScript's promises `do_something` doesn't immediately start inside the loop).

To wait for all futures to complete, you can use the [`join_all`](https://docs.rs/futures/latest/futures/future/fn.join_all.html) function, similar to [`Promise.allSettled`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Promise/allSettled) in JavaScript:

```rs
async fn multiple_things_in_parallel() {
  // ...
  futures::future::join_all(futures).await;
}
```

This works well enough when you know in advance how many futures you will be waiting for. That's not always the case, especially in a package manager where tasks may cascade into other tasks. A solution to this problem is to use a [`FuturesUnordered`](https://docs.rs/futures/latest/futures/stream/struct.FuturesUnordered.html) container, which allows pushing new futures.
