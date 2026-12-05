FROM rust:1.90-alpine3.22 AS bot-build
RUN apk add --no-cache musl-dev
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked --bin sledopyt-addresses

FROM golang:1.22-alpine AS gar-build
WORKDIR /app
COPY go.mod ./
COPY cmd/gar-fetch ./cmd/gar-fetch
RUN CGO_ENABLED=0 go build -o /bin/gar-fetch ./cmd/gar-fetch

FROM alpine:3.22
RUN apk add --no-cache 7zip ca-certificates
WORKDIR /app
COPY --from=bot-build /app/target/release/sledopyt-addresses /usr/local/bin/sledopyt-addresses
COPY --from=gar-build /bin/gar-fetch /usr/local/bin/gar-fetch
ENTRYPOINT ["/usr/local/bin/sledopyt-addresses"]
