use serde_json::{Value, json};

pub(super) fn identifier_schema() -> Value {
    json!({"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_-]+$"})
}
fn object(properties: Value, required: Value) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/components/schemas/{name}")})
}
fn envelope(data: Value) -> Value {
    object(
        json!({"ok":{"const":true},"request_id":identifier_schema(),"data":data}),
        json!(["ok", "request_id", "data"]),
    )
}
fn operation(name: &str, data: Value, parameters: Vec<Value>, body: Option<Value>) -> Value {
    let mut op = json!({"operationId":name,"security":[{"bearerAuth":[]}],"parameters":parameters,
        "responses":{"200":{"description":"Success","content":{"application/json":{"schema":data}}}},
        "description":"Unknown query/body fields are rejected. Request bodies are limited to 65536 bytes. Side-effecting operations are never automatically replayed."});
    for (status, description) in [
        ("400", "INVALID_ARGUMENT"),
        ("401", "UNAUTHORIZED"),
        ("403", "FORBIDDEN or APPROVAL_REQUIRED"),
        ("404", "NOT_FOUND"),
        ("405", "Method not supported"),
        ("409", "BUSY, LEASE_EXPIRED or IDENTITY_CHANGED"),
        ("413", "Request body exceeds limit (INVALID_ARGUMENT)"),
        ("429", "RATE_LIMITED"),
        ("503", "DEVICE_OFFLINE or OUTCOME_UNKNOWN"),
        ("504", "TIMEOUT"),
    ] {
        op["responses"][status] = json!({"description":description,"content":{"application/json":{"schema":reference("ErrorEnvelope")}}});
    }
    if let Some(schema) = body {
        op["requestBody"] =
            json!({"required":true,"content":{"application/json":{"schema":schema}}});
    }
    op
}
fn id_parameter() -> Value {
    json!({"name":"id","in":"path","required":true,"schema":identifier_schema()})
}

pub(super) fn document() -> Value {
    let id = identifier_schema();
    let ttl = json!({"type":"integer","minimum":15,"maximum":600,"default":60});
    let capability =
        json!({"type":"string","enum":["read_logs","approved_test_exchange","status","inventory"]});
    let kind = json!({"type":"string","enum":["uart","debug_probe","usb"]});
    let device = object(
        json!({"device_id":id,"kind":kind,"capabilities":{"type":"array","items":capability},"availability":{"enum":["offline","ready","faulted"]},"leased":{"type":"boolean"},"executing":{"type":"boolean"},"reconciliation_required":{"type":"boolean"}}),
        json!([
            "device_id",
            "kind",
            "capabilities",
            "availability",
            "leased",
            "executing",
            "reconciliation_required"
        ]),
    );
    let lease = object(
        json!({"lease_id":id,"group_id":id,"members":{"type":"array","items":id,"description":"Logical device IDs covered by this group lease."},"expires_in_ms":{"type":"integer","minimum":0,"description":"Remaining lease lifetime from the worker's monotonic clock origin at response projection."}}),
        json!(["lease_id", "group_id", "members", "expires_in_ms"]),
    );
    let job = object(
        json!({"job_id":id,"owner":id,"device_id":id,"state":{"enum":["queued","running","succeeded","failed","canceled","outcome_unknown"]}}),
        json!(["job_id", "owner", "device_id", "state"]),
    );
    let health = object(
        json!({"version":{"type":"string"},"uptime_ms":{"type":"integer","minimum":0},"backend":{"const":"mock"},"devices":{"type":"integer","minimum":0},"ready_adapters":{"type":"integer","minimum":0}}),
        json!([
            "version",
            "uptime_ms",
            "backend",
            "devices",
            "ready_adapters"
        ]),
    );
    let error = object(
        json!({"ok":{"const":false},"request_id":id,"error":object(json!({"code":{"enum":["UNAUTHORIZED","FORBIDDEN","NOT_FOUND","BUSY","LEASE_EXPIRED","DEVICE_OFFLINE","IDENTITY_CHANGED","TIMEOUT","RATE_LIMITED","APPROVAL_REQUIRED","INVALID_ARGUMENT","OUTCOME_UNKNOWN"]},"message":{"type":"string"},"retryable":{"const":false}}),json!(["code","message","retryable"]))}),
        json!(["ok", "request_id", "error"]),
    );
    let mut paths = json!({});
    for (path, method, name, data, parameters, body) in [
        (
            "/api/v1/health",
            "get",
            "lab_health",
            reference("HealthEnvelope"),
            vec![],
            None,
        ),
        (
            "/api/v1/devices",
            "get",
            "lab_list_devices",
            reference("DevicesEnvelope"),
            vec![json!({"name":"kind","in":"query","required":false,"schema":kind})],
            None,
        ),
        (
            "/api/v1/devices/{id}",
            "get",
            "lab_get_device",
            reference("DeviceEnvelope"),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/leases",
            "post",
            "lab_acquire",
            reference("LeaseEnvelope"),
            vec![],
            Some(object(
                json!({"device_id":id,"ttl_seconds":ttl}),
                json!(["device_id"]),
            )),
        ),
        (
            "/api/v1/leases/{id}/renew",
            "post",
            "lab_renew",
            reference("LeaseEnvelope"),
            vec![id_parameter()],
            Some(object(json!({"ttl_seconds":ttl}), json!(["ttl_seconds"]))),
        ),
        (
            "/api/v1/leases/{id}",
            "delete",
            "lab_release",
            reference("EmptyEnvelope"),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/jobs/{id}",
            "get",
            "job_status",
            reference("JobEnvelope"),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/jobs/{id}/cancel",
            "post",
            "job_cancel",
            reference("EmptyEnvelope"),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/openapi.json",
            "get",
            "openapi",
            json!({"type":"object","description":"This OpenAPI 3.1 document (not a domain envelope)."}),
            vec![],
            None,
        ),
    ] {
        paths[path][method] = operation(name, data, parameters, body);
    }
    json!({"openapi":"3.1.0","info":{"title":"DutKit mock gateway API","version":env!("CARGO_PKG_VERSION"),"description":"Shared authorized HTTP/MCP inventory, group leases and owned-job operations. UART logs, test exchange, debug I/O and operator actions are not supported in this slice. MCP transport is served at /mcp using the same operations."},"security":[{"bearerAuth":[]}],"paths":paths,
    "components":{"securitySchemes":{"bearerAuth":{"type":"http","scheme":"bearer"}},"schemas":{
        "ErrorEnvelope":error,"Device":device,"Lease":lease,"Job":job,"Health":health,
        "HealthEnvelope":envelope(reference("Health")),"DeviceEnvelope":envelope(reference("Device")),
        "DevicesEnvelope":envelope(json!({"type":"array","items":reference("Device")})),
        "LeaseEnvelope":envelope(reference("Lease")),"JobEnvelope":envelope(reference("Job")),"EmptyEnvelope":envelope(object(json!({}),json!([])))
    }}})
}
