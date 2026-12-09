#!/usr/bin/env python3
"""Deterministically generate the 200-endpoint / 250-schema enterprise stress fixture.

Writes:
  parity/fixtures/30_stress_200_endpoints.json         (the OpenAPI 3.0.3 spec)
  parity/fixtures/30_stress_200_endpoints.expect.json  (expected contract)

50 resources x 5 schemas = 250 schemas; 50 resources x 4 operations = 200 endpoints.
"""
import json
import os

RESOURCES = [
    "Account", "Address", "Alert", "Allocation", "Approval",
    "Asset", "AuditLog", "Batch", "BillingPlan", "Booking",
    "Budget", "Campaign", "Catalog", "Channel", "Claim",
    "Cluster", "Comment", "Contract", "Coupon", "Customer",
    "Dashboard", "Deployment", "Device", "Dispute", "Document",
    "Domain", "Driver", "Entitlement", "Environment", "EventRule",
    "Expense", "Facility", "FeatureFlag", "Folder", "Incident",
    "Integration", "Inventory", "Invoice", "JobRun", "KeyPair",
    "Lead", "License", "Location", "Metric", "Notification",
    "OrderLine", "Payout", "Policy", "Project", "Shipment",
]
STATUSES = ["active", "pending", "archived", "suspended"]


def lower_first(s: str) -> str:
    return s[0].lower() + s[1:]


def plural_path(s: str) -> str:
    return "/" + lower_first(s) + "s"


def build():
    assert len(RESOURCES) == 50, len(RESOURCES)
    schemas = {}
    paths = {}
    expect = {"models": [], "operations": {}}
    for i, res in enumerate(RESOURCES):
        prev = RESOURCES[i - 1]
        status = f"{res}Status"
        summary = f"{res}Summary"
        create = f"{res}Create"
        page = f"{res}Page"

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
            },
        }
        schemas[create] = {
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"type": "string"},
                "description": {"type": "string"},
                "amount": {"type": "number", "format": "double"},
                "tags": {"type": "array", "items": {"type": "string"}},
            },
        }
        schemas[page] = {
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
                "responses": {"200": {"description": "Page", "content": json_content(page)}},
            },
            "post": {
                "operationId": f"create{res}",
                "tags": [tag],
                "requestBody": {"required": True, "content": json_content(create)},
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
            "delete": {
                "operationId": f"delete{res}",
                "tags": [tag],
                "parameters": [id_param],
                "responses": {"204": {"description": "Deleted"}},
            },
        }

        expect["models"] += [res, status, summary, create, page]
        expect["operations"][f"list{res}s"] = f"GET {base}"
        expect["operations"][f"create{res}"] = f"POST {base}"
        expect["operations"][f"get{res}"] = f"GET {base}/{{id}}"
        expect["operations"][f"delete{res}"] = f"DELETE {base}/{{id}}"

    spec = {
        "openapi": "3.0.3",
        "info": {
            "title": "Enterprise 200-Endpoint Platform",
            "description": "Synthetic 200-endpoint / 250-schema enterprise API spec for JVM vs Rust scale benchmarking.",
            "version": "1.0.0",
        },
        "servers": [{"url": "https://enterprise.example.com/v1"}],
        "paths": paths,
        "components": {"schemas": schemas},
    }
    expect["models"].sort()
    assert len(schemas) == 250, len(schemas)
    assert sum(len(v) for v in paths.values()) == 200
    return spec, expect


def main():
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "parity", "fixtures")
    spec, expect = build()
    with open(os.path.join(root, "30_stress_200_endpoints.json"), "w") as f:
        json.dump(spec, f, indent=2, sort_keys=True)
        f.write("\n")
    with open(os.path.join(root, "30_stress_200_endpoints.expect.json"), "w") as f:
        json.dump(expect, f, indent=2, sort_keys=True)
        f.write("\n")
    print("wrote 200-endpoint stress fixture: 250 schemas, 200 operations")


if __name__ == "__main__":
    main()
