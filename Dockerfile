# Build stage
FROM nixpkgs:23.11 as builder

# Set up the environment
ENV NIXPKGS_ALLOW_UNFREE=1
ENV NIX_ALLOW_UNSAFE_WORKFLOWS=1

# Build the tile-service
RUN nix build .#tile-server

# Runtime stage
FROM nixpkgs:23.11

# Copy the binary from the build stage
COPY --from=builder /nix/store/*-tile-server/bin/tile-server /usr/local/bin/tile-server

# Set the entrypoint
ENTRYPOINT ["/usr/local/bin/tile-server"]