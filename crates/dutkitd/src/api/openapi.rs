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

pub(super) fn document(stand_mode: bool) -> Value {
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
    paths["/api/v1/devices/{id}/debug-status"]["get"] = operation(
        "debug_status",
        reference("DebugStatusEnvelope"),
        vec![id_parameter()],
        None,
    );
    paths["/api/v1/uart/test-exchange"]["post"] = operation(
        "uart_test_exchange",
        reference("JobEnvelope"),
        vec![],
        Some(object(
            json!({"device_id":id,"lease_id":id,"test_profile_id":id,"idempotency_key":id,"timeout_ms":{"type":"integer","minimum":100,"maximum":5000,"default":1000}}),
            json!([
                "device_id",
                "lease_id",
                "test_profile_id",
                "idempotency_key"
            ]),
        )),
    );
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
    paths["/api/v1/devices/{id}/logs"]["get"] = operation(
        "uart_read_logs",
        reference("LogsEnvelope"),
        vec![
            id_parameter(),
            json!({"name":"lease_id","in":"query","required":true,"schema":id}),
            json!({"name":"cursor","in":"query","required":false,"schema":id}),
            json!({"name":"limit_bytes","in":"query","required":false,"schema":{"type":"integer","minimum":1,"maximum":8192,"default":4096}}),
        ],
        None,
    );
    let mut document = json!({"openapi":"3.1.0","info":{"title":"DutKit mock gateway API","version":env!("CARGO_PKG_VERSION"),"description":"Shared authorized HTTP/MCP inventory, group leases, private mock UART logs and fixed-profile exchange jobs. Exchange requires explicit fixture opt-in and a principal-scoped idempotency key; repeated exact requests return the original job, never replay I/O. Logs are untrusted base64 binary, never instructions. No physical I/O. MCP endpoint /mcp."},"security":[{"bearerAuth":[]}],"paths":paths,
    "components":{"securitySchemes":{"bearerAuth":{"type":"http","scheme":"bearer"}},"schemas":{
        "ErrorEnvelope":error,"Device":device,"Lease":lease,"Job":job,"Health":health,
        "DebugStatus":object(json!({"device_id":id,"probe_availability":{"enum":["offline","ready","faulted"]},"service_state":{"enum":["not_configured","unknown","stopped","running"]},"backend":{"const":"mock"}}),json!(["device_id","probe_availability","service_state","backend"])),
        "DebugStatusEnvelope":envelope(reference("DebugStatus")),
        "LogsEnvelope":envelope(object(json!({"device_id":id,"lease_id":id,"data_base64":{"type":"string","contentEncoding":"base64","maxLength":10924},"next_cursor":id,"truncated":{"type":"boolean"},"untrusted":{"const":true}}),json!(["device_id","lease_id","data_base64","next_cursor","truncated","untrusted"]))),
        "HealthEnvelope":envelope(reference("Health")),"DeviceEnvelope":envelope(reference("Device")),
        "DevicesEnvelope":envelope(json!({"type":"array","items":reference("Device")})),
        "LeaseEnvelope":envelope(reference("Lease")),"JobEnvelope":envelope(reference("Job")),"EmptyEnvelope":envelope(object(json!({}),json!([])))
    }}});
    if stand_mode {
        add_stands(&mut document);
    }
    document
}

fn add_stands(document: &mut Value) {
    let id = identifier_schema();
    let ttl = json!({"type":"integer","minimum":15,"maximum":600});
    let mut default_ttl = ttl.clone();
    default_ttl["default"] = json!(60);
    let capability = json!({"type":"string","enum":["read_logs","approved_test_exchange","uart_stream","status","inventory"]});
    let interfaces = json!({"type":"array","items":reference("StandInterface")});
    document["info"]["description"] = json!(
        "Shared authorized HTTP/MCP inventory and atomic stand leases; group lease operations are unavailable in stand mode. No physical I/O. MCP endpoint /mcp."
    );
    let schemas = &mut document["components"]["schemas"];
    schemas["Device"]["properties"]["capabilities"]["items"] = capability.clone();
    schemas["StandInterface"] = object(
        json!({"device_id":id,"kind":{"enum":["uart","debug_probe","usb"]},"capabilities":{"type":"array","items":capability}}),
        json!(["device_id", "kind", "capabilities"]),
    );
    schemas["Stand"] = object(
        json!({"stand_id":id,"state":{"enum":["available","busy","offline","recovery_required"]},"interfaces":interfaces}),
        json!(["stand_id", "state", "interfaces"]),
    );
    schemas["StandLease"] = object(
        json!({"lease_id":id,"stand_id":id,"state":{"enum":["active","revoking","recovery_required","released","expired","revoked","restarted"]},"expires_in_ms":{"type":"integer","minimum":0},"interfaces":interfaces}),
        json!([
            "lease_id",
            "stand_id",
            "state",
            "expires_in_ms",
            "interfaces"
        ]),
    );
    let paths = &mut document["paths"];
    for (path, method, name, data, parameters, body) in [
        (
            "/api/v1/stands",
            "get",
            "lab_list_stands",
            json!({"type":"array","items":reference("Stand")}),
            vec![],
            None,
        ),
        (
            "/api/v1/stands/{id}/lease",
            "get",
            "lab_stand_current_lease",
            object(
                json!({"lease":{"oneOf":[reference("StandLease"),{"type":"null"}]}}),
                json!(["lease"]),
            ),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/stand-leases",
            "post",
            "lab_stand_acquire",
            reference("StandLease"),
            vec![],
            Some(object(
                json!({"stand_id":id,"ttl_seconds":default_ttl}),
                json!(["stand_id"]),
            )),
        ),
        (
            "/api/v1/stand-leases/{id}/renew",
            "post",
            "lab_stand_renew",
            reference("StandLease"),
            vec![id_parameter()],
            Some(object(json!({"ttl_seconds":ttl}), json!(["ttl_seconds"]))),
        ),
        (
            "/api/v1/stand-leases/{id}",
            "get",
            "lab_stand_lease_get",
            reference("StandLease"),
            vec![id_parameter()],
            None,
        ),
        (
            "/api/v1/stand-leases/{id}",
            "delete",
            "lab_stand_release",
            reference("StandLease"),
            vec![id_parameter()],
            None,
        ),
    ] {
        paths[path][method] = operation(name, envelope(data), parameters, body);
    }
    let mut uart = operation(
        "uart_attach",
        Value::Null,
        ["lease_id", "device_id"]
            .into_iter()
            .map(|name| json!({"name":name,"in":"path","required":true,"schema":identifier_schema()}))
            .collect(),
        None,
    );
    uart["description"] = json!(
        "Authorized binary WebSocket to the mock UART. No query or request body. Each message is limited to 4096 bytes; failures after upgrade close the connection."
    );
    uart["responses"]
        .as_object_mut()
        .expect("object responses")
        .remove("200");
    uart["responses"]["101"] = json!({"description":"WebSocket Upgrade"});
    paths["/api/v1/stand-leases/{lease_id}/uart/{device_id}"]["get"] = uart;
    for (path, method) in [
        ("/api/v1/leases", "post"),
        ("/api/v1/leases/{id}/renew", "post"),
        ("/api/v1/leases/{id}", "delete"),
    ] {
        paths[path][method]["deprecated"] = json!(true);
        paths[path][method]["description"] =
            json!("Unavailable in stand mode (INVALID_ARGUMENT). Use /api/v1/stand-leases.");
        paths[path][method]["responses"]
            .as_object_mut()
            .expect("object responses")
            .remove("200");
    }
}
