FROM rust:1.93-bookworm AS build
WORKDIR /build
COPY Cargo.* ./
COPY src/ ./src/
RUN cargo build --release --locked --bin inference-audit

FROM debian:bookworm-slim
COPY --from=build /build/target/release/inference-audit /usr/local/bin/inference-audit
USER 10001:10001
EXPOSE 8080 9090
ENTRYPOINT ["inference-audit"]
CMD ["serve"]
