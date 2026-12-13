# Live RubinOT na VPS: só o modo terminal (sem tela), poucos MB de RAM.
# Primeiro login: veja o código nos logs e confirme em twitch.tv/activate. O token fica no volume /data.
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
RUN cargo build --release --locked --no-default-features

FROM debian:bookworm-slim
RUN useradd --create-home --uid 1000 live && mkdir -p /data && chown live:live /data
COPY --from=build /src/target/release/live-rubinot /usr/local/bin/live-rubinot
USER live
ENV DATA_DIR=/data
VOLUME /data
CMD ["live-rubinot", "--terminal"]
