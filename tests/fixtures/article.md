# How Goroutines Wait

A goroutine is a lightweight thread managed by the Go runtime. When a goroutine blocks on a channel, the scheduler parks it and runs another one on the same thread.

## What it costs

- Each goroutine starts with a stack of about 2,048 bytes.
- A blocked goroutine uses memory but no processor time.
- A deadlock happens when every goroutine waits for another one.

```go
results := make(chan int)
go func() { results <- 42 }()
```

| Tool | Best for |
|---|---|
| Channel | Passing ownership of data |
| Mutex | Protecting shared state |

The runtime also balances the workload across processors, which keeps latency low and throughput high without any work from the programmer.
