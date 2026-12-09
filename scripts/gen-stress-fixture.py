#!/usr/bin/env python3
"""Deterministically generate the 80-endpoint / 120-schema stress fixture.

Writes:
  parity/fixtures/16_stress_80_endpoints.json         (the OpenAPI 3.0.3 spec)
  parity/fixtures/16_stress_80_endpoints.expect.json  (expected contract, independent of the Rust engine)

20 resources x 6 schemas = 120 schemas; 20 resources x 4 operations = 80 endpoints.
"""
import json
import os

RESOURCES = [
    "Account", "Address", "Asset", "Booking", "Campaign", "Contract", "Coupon", "Device",
    "Dispute", "Driver", "Facility", "Invoice", "Lead", "Payout", "Policy", "Project",
    "Refund", "Shipment", "Ticket", "Vehicle",
]
STATUSES = ["active", "pending", "archived", "suspended"]


def lower_first(s: str) -> str:
    return s[0].lower() + s[1:]


def plural_path(s: str) -> str:
    return "/" + lower_first(s) + "s"


def build():
    schemas = {}
    paths = {}
    expect = {"models": [], "fields": {}, "enums": {}, "operations": {}}
    for i, res in enumerate(RESOURCES):
        prev = RESOURCES[i - 1]
        status = f"{res}Status"
        summary = f"{res}Summary"
        schemas[status] = {"type": "string", "enum": STATUSES}
        schemas[summary] = {
            "type": "object",
            "required": ["id", "name"],
            "properties": {
                "id": {"type": "string", "format": "uuid"},
                "name": {"type": "string"},
                "status": {"$ref": f"#/components/schemas/{status}"},
            },
        }
        schemas[res] = {
            "type": "object",
            "required": ["id", "name", "status", "createdAt"],
            "properties": {
                "id": {"type": "string", "format": "uuid"},
                "name": {"type": "string"},
                "description": {"type": "string", "nullable": True},
                "status": {"$ref": f"#/components/schemas/{status}"},
                "createdAt": {"type": "string", "format": "date-time"},
                "amount": {"type": "number", "format": "double"},
                "count": {"type": "integer", "format": "int32"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "metadata": {"type": "object", "additionalProperties": {"type": "string"}},
                "owner": {"$ref": f"#/components/schemas/{prev}Summary"},
                "children": {"type": "array", "items": {"$ref": f"#/components/schemas/{summary}"}},
            },
        }
        schemas[f"{res}Create"] = {
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"type": "string"},
                "description": {"type": "string"},
                "amount": {"type": "number", "format": "double"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "ownerId": {"type": "string", "format": "uuid"},
            },
        }
        schemas[f"{res}Update"] = {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "description": {"type": "string", "nullable": True},
                "status": {"$ref": f"#/components/schemas/{status}"},
                "metadata": {"type": "object", "additionalProperties": {"type": "string"}},
            },
        }
        schemas[f"{res}Page"] = {
            "type": "object",
            "required": ["items", "hasMore"],
            "properties": {
                "items": {"type": "array", "items": {"$ref": f"#/components/schemas/{res}"}},
                "nextCursor": {"type": "string"},
                "hasMore": {"type": "boolean"},
            },
        }
        tag = lower_first(res)
        ref = lambda n: {"$ref": f"#/components/schemas/{n}"}  # noqa: E731
        json_content = lambda n: {"application/json": {"schema": ref(n)}}  # noqa: E731
        base = plural_path(res)
        id_param = {"name": "id", "in": "path", "required": True, "schema": {"type": "string", "format": "uuid"}}
        paths[base] = {
            "get": {
                "operationId": f"list{res}s",
                "tags": [tag],
                "parameters": [
                    {"name": "cursor", "in": "query", "schema": {"type": "string"}},
                    {"name": "limit", "in": "query", "schema": {"type": "integer", "format": "int32"}},
                    {"name": "status", "in": "query", "schema": ref(status)},
                ],
                "responses": {"200": {"description": "Page", "content": json_content(f"{res}Page")}},
            },
            "post": {
                "operationId": f"create{res}",
                "tags": [tag],
                "requestBody": {"required": True, "content": json_content(f"{res}Create")},
                "responses": {"201": {"description": "Created", "content": json_content(res)}},
            },
        }
        paths[base + "/{id}"] = {
            "get": {
                "operationId": f"get{res}",
                "tags": [tag],
                "parameters": [id_param],
                "responses": {"200": {"description": "Item", "content": json_content(res)}},
            },
            "patch": {
                "operationId": f"update{res}",
                "tags": [tag],
                "parameters": [id_param, {"name": "If-Match", "in": "header", "schema": {"type": "string"}}],
                "requestBody": {"required": True, "content": json_content(f"{res}Update")},
                "responses": {"200": {"description": "Updated", "content": json_content(res)}},
            },
        }
        expect["models"] += [res, status, summary, f"{res}Create", f"{res}Update", f"{res}Page"]
        expect["fields"][res] = {
            "required": ["id", "name", "status", "createdAt"],
            "optional": ["description", "amount", "count", "tags", "metadata", "owner", "children"],
        }
        expect["fields"][f"{res}Page"] = {"required": ["items", "hasMore"], "optional": ["nextCursor"]}
        expect["enums"][status] = STATUSES
        expect["operations"][f"list{res}s"] = f"GET {base}"
        expect["operations"][f"create{res}"] = f"POST {base}"
        expect["operations"][f"get{res}"] = f"GET {base}/{{id}}"
        expect["operations"][f"update{res}"] = f"PATCH {base}/{{id}}"
    spec = {
        "openapi": "3.0.3",
        "info": {
            "title": "Stress Platform",
            "description": "Synthetic 80-endpoint / 120-schema spec for latency and peak-RSS benchmarking.",
            "version": "1.0.0",
        },
        "servers": [{"url": "https://stress.example.com"}],
        "paths": paths,
        "components": {"schemas": schemas},
    }
    expect["models"].sort()
    assert len(schemas) == 120, len(schemas)
    assert sum(len(v) for v in paths.values()) == 80
    return spec, expect


def main():
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "parity", "fixtures")
    spec, expect = build()
    with open(os.path.join(root, "16_stress_80_endpoints.json"), "w") as f:
        json.dump(spec, f, indent=2, sort_keys=True)
        f.write("\n")
    with open(os.path.join(root, "16_stress_80_endpoints.expect.json"), "w") as f:
        json.dump(expect, f, indent=2, sort_keys=True)
        f.write("\n")
    print("wrote stress fixture: 120 schemas, 80 operations")


if __name__ == "__main__":
    main()
